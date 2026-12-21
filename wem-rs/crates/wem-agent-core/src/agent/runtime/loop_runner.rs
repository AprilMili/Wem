//! Agentic Loop — 编排核心
//!
//! 给定一条输入，驱动「LLM 思考 → 工具调用 → 结果反馈 → 再思考」的循环，直到模型主动结束。
//!
//! 这个文件只管一次 Run 的状态推进。五个状态：准备（取走新输入、组装上下文）、
//! 问模型、跑工具、判断（模型不再调用工具时看能否结束）、收工（落定）。
//!
//! 旁路各挂在其中一个状态上：
//! - steer：准备的开头排空队列并入本轮输入（忙时入队的即时纠正，排队的在前）
//! - 压缩触发：准备时按组装出口估算、问模型后按真实 usage 校准 → 后台压缩，下个 step 边界替换
//! - 超窗恢复：问模型报超窗 → 填账 + 就地压缩 + 重发一次
//! - Stop hook：判断时闸门（block = 强制继续；连续拒绝 3 次放行）
//! - 催回报：判断时子 agent 没交报告就注入提醒（最多 3 次；等后台任务时放行，完成通知会唤醒它继续）
//!
//! 工具执行：循环只经 ToolRunner 交一批调用、拿回每条一个结果；并行、串行、
//! 审批、审计都在执行门（tool_gate）里，循环不认识工具本体。

use std::sync::Arc;

use futures::StreamExt;
use tokio::sync::Mutex;

use crate::agent::events::{AgentUpdate, LoopPhase, tool_call_end_summary};
use crate::agent::message::MessageSender;
use crate::agent::runtime::run_ended::{RunEnded, RunOutcome};

/// 一次落定的记账分类（完成/取消/失败），settle_run 按它记一笔
enum RunStat {
    Completed,
    Cancelled,
    Failed,
}
use crate::agent::runtime::component_set::{ComponentHandle, ComponentSet, load};
use crate::agent::runtime::{
    AssembleRequest, CompactMode, ContextHandle, ContextProjector, ProviderInput,
    effective_context_budget_tokens,
};

use crate::agent::message::AgentMessage;
use crate::agent::runtime::AgentRunState;
use crate::agent::runtime::recorder::{ModelOutputFact, ToolResultFact, ToolUseFact};
use crate::agent::tools::{EventSink, ToolResult};
use crate::model::retry::{self, RetryPolicy};
use crate::model::vocabulary::{Usage, has_any};
use crate::model::{GenerationEvent, ModelApiError};

use super::error::{AgentError, panic_message};
use super::tool_batch::{
    PendingToolCall, call_names, canonicalize_tool_names, enforce_batch_budget,
    malformed_tool_calls, reorder_tool_results,
};
use super::tool_gate::{ToolCallOutcome, ToolGate, ToolRunner};

/// 连续失败保护阈值：连续 N 步工具调用全部失败 → 终止循环（防模型死循环烧 token）
const MAX_CONSECUTIVE_TOOL_FAILURES: u32 = 4;

/// Stop hook 连续拒绝上限：超过则强制放行（闸门有效，但不把会话锁死）
const MAX_STOP_DENIALS: u32 = 3;

/// 子 agent 忘记交回报告的提醒上限：模型不配合时继续注入只会烧 token
const MAX_REPORT_NUDGES: u32 = 3;

/// 连续收到结构不完整工具调用的提醒上限：整批丢弃后让模型重试；
/// 连续失败时停止本轮，避免反复消耗 token。
const MAX_INVALID_TOOL_CALL_NUDGES: u32 = 3;

/// 一次模型调用的完整输入（step 级定格快照）。
/// 装本 Turn 已解析的 api 与本 Step 的上下文。工作目录不在快照里，执行侧
/// 自己从运行时的出生档案现取；工具集合随上下文冻结，声明与执行共用同一份
struct StepInput {
    model: String,
    /// 本 Turn 解析出的协议适配器；None = 模型未注册
    api: Option<Arc<dyn crate::model::ModelApi>>,

    /// 给模型什么：ContextManager 的组装产物整体收进来（system + messages
    /// + 工具声明面）。不拆成散件——上下文是一件事，拆分等于重复一遍组装
    context: crate::agent::runtime::ModelContext,
}

/// 一个 Turn 解析出来的模型路由与上下文预算。Turn 内的所有 Step 共用；
/// 外部修改会话模型只影响下一个 Turn。
struct ResolvedModel {
    model: String,
    api: Option<Arc<dyn crate::model::ModelApi>>,
    context_budget_tokens: u32,
}

/// 一个 Turn 开始时定格的东西，Turn 内所有读写组件的地方共用这一份：组件集快照、
/// 解析出的模型、按这份快照造的执行门。收尾前又排进新输入就开下一个 Turn 重新拍
struct Turn {
    components: Arc<ComponentSet>,
    model: ResolvedModel,
    tool_runner: Arc<dyn ToolRunner>,
}

/// 一段 step 循环跑完后的去处：这一轮已落定；同一个 Turn 接着跑（催回报、Stop hook
/// 拦下，模型与组件集都不换）；收尾前又排进了新输入，下一个 Turn 重新拍快照、重新解析
enum StepFlow {
    Settled,
    Continue,
    NextTurn,
}

struct ModelOutput {
    text_response: String,
    /// 思考链全文（工具步必须回传，见 model::vocabulary::content 的头注释）
    thinking: String,
    /// 思考签名（Anthropic 系；落盘后原样回传）
    thinking_signature: Option<String>,
    tool_calls: Vec<PendingToolCall>,
    usage: Option<Usage>,
    /// 这条流由哪个端点服务，随用量事件报给界面
    endpoint: Option<String>,
}

/// 一次生成尝试的失败分类。可重试的两档（建流失败、流中断且尚无产出）都
/// 透传底层错误的重试建议；超长与已有产出的中断按各自路径收尾，不重放
#[derive(Debug)]
enum GenerationFailure {
    /// 上下文超长：重试同一条请求必然再失败，恢复在 run 层（压缩重发）
    ContextTooLong(String),
    /// 建流失败：与流中断同一套重试策略（计数器只有外层这一份）
    Build(ModelApiError),
    /// 收尾（finish）失败：不重放
    ModelApi(ModelApiError),
    /// 已有产出后的中断：保住已生成内容，交给 run 层落盘收尾
    PartialOutput { text: String, thinking: String },
    /// 尚无产出的中断：可重试（是否真重试与等待多久都听底层错误的）
    EmptyStream(ModelApiError),
}

impl retry::Retryable for GenerationFailure {
    fn is_retryable(&self) -> bool {
        match self {
            Self::Build(error) | Self::EmptyStream(error) => error.is_retryable(),
            _ => false,
        }
    }

    fn retry_after(&self) -> Option<std::time::Duration> {
        match self {
            Self::Build(error) | Self::EmptyStream(error) => error.retry_after(),
            _ => None,
        }
    }
}

impl GenerationFailure {
    fn into_agent_error(self) -> AgentError {
        match self {
            Self::ContextTooLong(message) => AgentError::ContextTooLong(message),
            Self::Build(error) | Self::ModelApi(error) => {
                AgentError::ModelApiError(error.to_string())
            }
            Self::PartialOutput { text, thinking } => {
                AgentError::StreamInterrupted { text, thinking }
            }
            Self::EmptyStream(error) => AgentError::StreamError(error.to_string()),
        }
    }
}

/// 一次消息的循环执行体：每条消息新建实例，跑完即弃（上层 spawn 后自生自灭）。
/// 跨步延续的状态（计量、审批等待、消息历史）不住在实例里，
/// 住在下面各字段指向的共享容器里——实例无状态，随手扔。
pub struct AgentLoop {
    /// 业务作用域的关联键（消息历史寻址；上层句柄不进来——运行期只需要 id）
    scope_id: String,
    /// 组件集的共享句柄：每个 Turn 开始 load 一张快照，Turn 内不再读它
    pub(crate) components: ComponentHandle,
    /// 上下文管理器（组装/压缩/计量；会话级句柄，跨 loop 存活）
    pub(crate) context_manager: ContextHandle,
    retry_policy: RetryPolicy,
    /// 当前轮的取消令牌（runtime 轮级令牌的 clone；deliver 起每一轮都会换
    /// 新令牌——一次性信号，不换则上一轮 abort 的旧令牌会让本轮起步即退出）
    pub(crate) cancel: tokio_util::sync::CancellationToken,
    /// 会话运行时状态（审批等待 / 请求去重；会话级）
    pub(crate) runtime: Arc<Mutex<crate::agent::runtime::AgentRuntime>>,
}

/// 一轮里跨步骤累计的状态，按用途分三组：步数、token 预算的账、几道「连续到
/// 第几次」的保护。放在一处，免得在循环体里散成变量
struct LoopState {
    step: StepCounter,
    budget: BudgetMeter,
    failure: FailureGuard,
}

/// 步数：界面显示用，不设上限（上限只来自 token 预算）
#[derive(Default)]
struct StepCounter {
    count: u32,
}

/// 单轮 token 预算的账
#[derive(Default)]
struct BudgetMeter {
    used: u64,
    /// 单轮 token 上限，None 表示不限
    cap: Option<u64>,
    /// 到线后已经请模型收尾过一次：只提醒一次，之后仍在涨才硬停
    exhausted: bool,
}

/// 几道「连续到第几次」的保护，到了上限各自终止或放行
#[derive(Default)]
struct FailureGuard {
    /// 连续几步的工具调用全部失败
    consecutive_failures: u32,
    /// Stop hook 连续拒绝了几次
    stop_denials: u32,
    /// 催子 agent 回报过几次
    report_nudges: u32,
    /// 模型连续几次返回不完整的工具调用
    invalid_calls: u32,
}

impl LoopState {
    fn new(budget: Option<u64>) -> Self {
        Self {
            step: StepCounter::default(),
            budget: BudgetMeter {
                cap: budget,
                ..Default::default()
            },
            failure: FailureGuard::default(),
        }
    }
}

impl AgentLoop {
    // ─── 构造与出口 ────────────────────────────────────────────────────────

    pub(crate) fn new(
        scope_id: String,
        components: ComponentHandle,
        cancel: tokio_util::sync::CancellationToken,
        context_manager: ContextHandle,
        runtime: Arc<Mutex<crate::agent::runtime::AgentRuntime>>,
    ) -> Self {
        Self {
            scope_id,
            components,
            context_manager,
            retry_policy: RetryPolicy::default(),
            cancel,
            runtime,
        }
    }

    /// 核心生成的通知：交业务落记录，落盘成功后进上下文（那条是内核构造的，
    /// 不必绕一圈交回）
    async fn record_notice(
        &self,
        components: &ComponentSet,
        message: AgentMessage,
    ) -> Result<(), AgentError> {
        components.recorder.notice(message.clone()).await?;
        self.context_manager.append(vec![message]).await;
        Ok(())
    }

    /// 业务交回的消息组逐条进上下文（事实已持久，这里只管窗口）
    async fn append_all(&self, messages: Vec<AgentMessage>) {
        for message in messages {
            self.context_manager.append(vec![message]).await;
        }
    }

    /// 投递排队的输入（待投递队列的消费点）：每条走正常 user 消息路径
    /// 取走的排队输入：事实交业务（销账 + 落记录），回来进窗口、再广播销账事件。
    /// 顺序即不变量：事件发出时事实已在记录里，重建不会双份
    async fn record_claimed_inputs(
        &self,
        components: &ComponentSet,
        inputs: Vec<crate::agent::inbox::PendingMessage>,
    ) -> Result<(), AgentError> {
        let messages = components.recorder.claimed_inputs(&inputs).await?;
        self.append_all(messages).await;
        for input in &inputs {
            // 入队时消息已构造完整（含多模态附件块）；只有附件、没有文本块时
            // 正文为空，事件带上空正文即可
            let text = input
                .input
                .message
                .text_content()
                .unwrap_or_default()
                .to_string();
            components
                .sink
                .emit(AgentUpdate::InputClaimed {
                    id: input.id.clone(),
                    text,
                    origin: input.input.origin.clone(),
                })
                .await;
        }
        Ok(())
    }
    /// 模型输出事实：交业务落记录（assistant 消息在业务侧拼装），回来进上下文
    async fn record_model_output(
        &self,
        components: &ComponentSet,
        output: &ModelOutput,
    ) -> Result<(), AgentError> {
        if output.text_response.is_empty()
            && output.thinking.is_empty()
            && output.tool_calls.is_empty()
        {
            return Ok(());
        }
        let fact = ModelOutputFact {
            thinking: output.thinking.clone(),
            thinking_signature: output.thinking_signature.clone(),
            text_response: output.text_response.clone(),
            tool_calls: output
                .tool_calls
                .iter()
                .map(|tc| ToolUseFact {
                    id: tc.id.clone(),
                    name: tc.name.clone(),
                    args_json: tc.args_json.clone(),
                })
                .collect(),
        };
        let message = components.recorder.model_output(&fact).await?;
        self.context_manager.append(vec![message]).await;
        Ok(())
    }
    /// 这就是子 agent 的「等待」状态：允许它结束本轮、回 Idle，
    /// 任务完成通知（steer）会在下一步边界唤醒它继续
    async fn has_running_background_tasks(&self, components: &ComponentSet) -> bool {
        let agent_id = self.runtime.lock().await.agent_id.clone();
        let Some(agent_id) = agent_id.as_deref() else {
            return false;
        };
        components.execution.background.has_running(agent_id).await
    }

    // ─── 主干 ──────────────────────────────────────────────────────────────

    /// 输入已由调用方入队（AgentRuntime::deliver 写待投递队列），循环从队列接管。
    /// panic 隔离在此收口：循环或工具里未捕获的 panic 转成普通失败
    ///（错误事件 + 落定 + 状态回退），会话不再悬挂在 Running。
    pub async fn run(&self) -> Result<(), AgentError> {
        let started = std::time::Instant::now();
        let inner = std::panic::AssertUnwindSafe(self.run_inner());
        let result = match futures::FutureExt::catch_unwind(inner).await {
            Ok(result) => result,
            Err(payload) => {
                let reason = panic_message(&payload);
                tracing::error!(reason = %reason, "agent loop panicked");
                let err = AgentError::Internal(format!("panic: {reason}"));
                let components = load(&self.components);
                Err(self.settle_failed(&components, err).await)
            }
        };
        // 收口日志：所有终结点（完成/取消/失败/panic）都经过这里——
        // 「这一轮干了多久、成没成」有单一记录点
        let agent = self.agent_name().await;
        tracing::info!(
            session = %self.scope_id,
            agent = %agent,
            elapsed_ms = started.elapsed().as_millis() as u64,
            ok = result.is_ok(),
            "loop end"
        );
        result
    }

    /// 日志里的 agent 名：出生档案里的事实，从运行时读
    async fn agent_name(&self) -> String {
        self.runtime.lock().await.agent_name()
    }

    /// 循环本体，在 run 的隔离外壳之内。出错一律交给这里收口：切到失败阶段、落定、
    /// 把会话状态退回去。循环内部不各写一遍，也就没有哪条失败路径会漏掉收口
    async fn run_inner(&self) -> Result<(), AgentError> {
        let agent = self.agent_name().await;
        tracing::info!(
            session = %self.scope_id,
            agent = %agent,
            "loop start"
        );
        let mut phase = LoopPhase::Initializing;
        if let Err(error) = self.run_turn(&mut phase).await {
            // 失败路径没有 Turn 可用：事件出口只能运行中换之外的组件，读当前快照即可
            let components = load(&self.components);
            self.advance_phase(&components, &mut phase, LoopPhase::Failed)
                .await?;
            return Err(self.settle_failed(&components, error).await);
        }
        Ok(())
    }

    /// 跑完这次 Run：每个 Turn 开始拍一张组件集快照、取走排队输入、解析模型、造执行门，
    /// 进 step 循环推进到这一轮结束；收尾前又排进新输入就开下一个 Turn。正常结束
    /// （完成、取消）在循环里落定后返回 Ok，出错抛给 run_inner
    async fn run_turn(&self, phase: &mut LoopPhase) -> Result<(), AgentError> {
        let budget = self.runtime.lock().await.budget_tokens;
        let mut state = LoopState::new(budget);
        let mut turn = self.open_turn().await?;
        self.advance_phase(&turn.components, phase, LoopPhase::PreparingStep)
            .await?;
        loop {
            match self.run_steps(&turn, phase, &mut state).await? {
                StepFlow::Settled => return Ok(()),
                StepFlow::Continue => {}
                StepFlow::NextTurn => turn = self.open_turn().await?,
            }
        }
    }

    /// Turn 开始：拍组件集快照 → 取走排队输入 → 工具面有增减就通知模型 → 解析模型 →
    /// 按这份快照造执行门。先取走排队里的输入（空闲起轮时积压的、竞态窗口里入队的），
    /// 先于任何新输入落位，保持「排队的在前、新说的在后」。用户输入只有队列这一条入口：
    /// deliver 入队，这里与每个 step 边界取走、落账、进上下文
    async fn open_turn(&self) -> Result<Turn, AgentError> {
        let components = load(&self.components);
        let drained = { self.runtime.lock().await.inbox.claim_next_step() };
        self.record_claimed_inputs(&components, drained).await?;
        self.runtime.lock().await.set_state(AgentRunState::Running);
        self.announce_tool_surface(&components).await?;
        let model = self.resolve_turn_model(&components).await;
        // 执行门是 Turn 级对象：按这一拍的组件集快照新造，带本轮的取消令牌
        let tool_runner: Arc<dyn ToolRunner> = Arc::new(ToolGate::new(
            components.clone(),
            self.runtime.clone(),
            self.context_manager.clone(),
            self.cancel.clone(),
        ));
        Ok(Turn {
            components,
            model,
            tool_runner,
        })
    }

    /// 工具面有增减就注入一条通知：模型不会凭记忆去调已经没了的工具。
    /// 上一 Turn 的名单记在运行时上，跨 Turn、跨 Run 都比
    async fn announce_tool_surface(&self, components: &ComponentSet) -> Result<(), AgentError> {
        let change = {
            let mut rt = self.runtime.lock().await;
            let names = components
                .surface
                .names(&rt.allowed_tools, &components.tools);
            rt.tool_surface_change(names)
        };
        let Some((added, removed)) = change else {
            return Ok(());
        };
        let notice = AgentMessage::notice(
            MessageSender::new("runtime-notice"),
            components.prompt.tools_changed(&added, &removed),
        );
        self.record_notice(components, notice).await
    }

    /// 一步一步跑完这个 Turn：每步取走新输入、组装上下文、问模型，再按输出跑工具
    /// 或收尾。不限步数，靠「模型不再调用工具」结束；连续失败、连续坏调用、Stop
    /// hook 连拒、催回报与 token 预算这几道保护都记在 LoopState
    async fn run_steps(
        &self,
        turn: &Turn,
        phase: &mut LoopPhase,
        state: &mut LoopState,
    ) -> Result<StepFlow, AgentError> {
        let components = turn.components.clone();
        loop {
            if self.cancel.is_cancelled() {
                self.finish_cancelled(&components, phase).await?;
                return Ok(StepFlow::Settled);
            }

            // 运行中、审批挂起期间入队的即时纠正，在这个安全点并入本轮输入
            let steered = { self.runtime.lock().await.inbox.claim_next_step() };
            self.record_claimed_inputs(&components, steered).await?;

            let input = self.prepare_step(turn).await?;
            self.broadcast_usage(&components, &input, None, None).await;
            // 圈数不设上限（上限只来自 token 预算）
            components
                .sink
                .emit(AgentUpdate::StepProgress {
                    step: state.step.count,
                })
                .await;
            state.step.count += 1;
            components.stats.record_step();

            self.advance_phase(&components, phase, LoopPhase::GeneratingModel)
                .await?;
            let mut output = self
                .generate_with_recovery(&components, &input, turn, state)
                .await?;

            canonicalize_tool_names(&mut output.tool_calls, &input.context.tool_set);
            let malformed = malformed_tool_calls(&output.tool_calls);
            if !malformed.is_empty() {
                // 有坏调用就整批作废（合法的一起），让模型重发——理由在
                // reject_malformed_calls
                output.tool_calls.clear();
            }
            self.record_model_output(&components, &output).await?;

            // 取消：不跑工具；assistant 已落盘的 tool_use 补配对后收尾
            //（配对约束见 record_cancelled_tool_results）
            if self.cancel.is_cancelled() {
                if !output.tool_calls.is_empty() {
                    self.record_cancelled_tool_results(&components, &output.tool_calls)
                        .await?;
                }
                self.finish_cancelled(&components, phase).await?;
                return Ok(StepFlow::Settled);
            }

            self.account_usage(&components, &output, &input, state)
                .await?;

            if !malformed.is_empty() {
                self.reject_malformed_calls(&components, &malformed, state)
                    .await?;
                continue;
            }
            state.failure.invalid_calls = 0;

            if output.tool_calls.is_empty() {
                return self.try_to_finish(&components, phase, state).await;
            }

            self.advance_phase(&components, phase, LoopPhase::ExecutingTools)
                .await?;
            self.run_tool_calls(turn, &output, &input, state).await?;
            // 循环边界信号，hook 与扩展消费，界面忽略
            components.sink.emit(AgentUpdate::LoopEnd).await;
            self.advance_phase(&components, phase, LoopPhase::PreparingStep)
                .await?;
        }
    }

    /// 过守卫（LoopPhase::can_advance_to 查合法转移图，拦跳步）→ 广播 PhaseChanged
    /// 给客户端（UI 的过程显示）→ 更新 current。非法转移返回错误，
    /// 调用点的 ? 会打断整个 run。
    /// phase 是 run() 的局部变量（不是 self 字段）：生命周期跟着一次 run 走。
    /// 没有订阅者时事件尽力送达即可（发不出去由出口自行丢弃）。
    async fn advance_phase(
        &self,
        components: &ComponentSet,
        current: &mut LoopPhase,
        next: LoopPhase,
    ) -> Result<(), AgentError> {
        if current.can_advance_to(next) {
            components
                .sink
                .emit(AgentUpdate::PhaseChanged { phase: next })
                .await;
            *current = next;
            Ok(())
        } else {
            Err(AgentError::InvalidPhaseTransition(format!(
                "{:?} -> {:?}",
                *current, next
            )))
        }
    }

    async fn finish_cancelled(
        &self,
        components: &ComponentSet,
        phase: &mut LoopPhase,
    ) -> Result<(), AgentError> {
        self.advance_phase(components, phase, LoopPhase::Cancelled)
            .await?;
        self.finish_completed(components, RunOutcome::Cancelled)
            .await;
        Ok(())
    }

    // ─── 问模型 ────────────────────────────────────────────────────────────

    /// 在 Turn 开始时解析模型路由与上下文预算。运行期间修改会话模型，
    /// 只影响下一个 Turn。
    async fn resolve_turn_model(&self, components: &ComponentSet) -> ResolvedModel {
        // 主 agent 没有 id（只是关联键）：空串就是「主」
        let (agent_key, context_max_tokens) = {
            let rt = self.runtime.lock().await;
            (
                rt.agent_id.clone().unwrap_or_default(),
                rt.context_max_tokens,
            )
        };
        let (model, api, model_window) = match components.model.resolve(&agent_key) {
            Ok(route) => (
                route.name,
                Some(route.api),
                Some(route.capabilities.context_window),
            ),
            Err(failure) => {
                // 路由失败的原因要留痕：模型未注册或没有对应端点，
                // 下游 generate_model_output 只报「模型未注册」，因只在日志里
                tracing::warn!(
                    model = %failure.requested,
                    %failure.message,
                    "模型路由失败"
                );
                (
                    failure.requested,
                    None,
                    failure
                        .capabilities
                        .map(|capabilities| capabilities.context_window),
                )
            }
        };
        let context_budget_tokens =
            effective_context_budget_tokens(model_window, context_max_tokens);
        ResolvedModel {
            model,
            api,
            context_budget_tokens,
        }
    }

    /// 上下文怎么组装、超限怎么压、token 怎么计量，全部委托 ContextManager
    ///（实现在 wem-agent 的 agent::context）；这里只把 Turn 定格的路由、预算与
    /// 工具面交给它，再把组装产物收成 StepInput
    async fn prepare_step(&self, turn: &Turn) -> Result<StepInput, AgentError> {
        let model = turn.model.model.clone();
        let api = turn.model.api.clone();

        let request = {
            let rt = self.runtime.lock().await;
            // 工具面由业务装配：每步按最新注册表重算（MCP 来源在线增减、来源开关
            // 都只在下一次解析生效），内核只认这份名单
            let tool_names = turn
                .components
                .surface
                .names(&rt.allowed_tools, &turn.components.tools);
            AssembleRequest {
                working_dir: rt.working_dir.clone(),
                model: turn.model.model.clone(),
                // 主 agent 没有 id（只是关联键）：空串就是「主」
                agent_id: rt.agent_id.clone().unwrap_or_default(),
                system_prompt_override: rt.system_prompt_override.clone(),
                // 这个 agent 的四样输入每步随请求交给管理器：策略、额度（Turn 换了
                // 模型就跟着换）、用户上下文、名册
                context_policy: rt.context_policy.clone(),
                context_budget_tokens: turn.model.context_budget_tokens,
                user_context: rt.user_context.clone(),
                roster_summary: rt.roster_summary.clone(),
                tools: turn.components.tools.clone(),
                tool_names,
                api: api.clone(),
            }
        };
        // 上下文只有一个出口：统一走组装器。模型未注册时 api 为 None，
        // 组装照常产出合法上下文，到 generate_model_output 再报「模型未注册」
        let assembled = self
            .context_manager
            .assemble(request)
            .await
            .map_err(AgentError::EventLog)?;

        // 压缩压不动（达 compact_max_retries）：警告一次，此后不再自动触发
        if let Some(notice) = self.context_manager.take_stalled_notice().await {
            turn.components
                .sink
                .emit(AgentUpdate::SystemNotice { text: notice })
                .await;
        }
        // assemble 出口估算也触发一次：冷启动首步没有真实 usage，这是兜底信号
        self.trigger_background_compaction(api.as_ref()).await;

        Ok(StepInput {
            model,
            api,
            context: assembled,
        })
    }

    /// 拿到这一步的模型输出，连同两条兜底：超窗就压缩后重发一次；断流先保住已生成
    /// 的内容再收尾。模型调用失败照常上抛（换模型由业务在下一轮决定）
    async fn generate_with_recovery(
        &self,
        components: &ComponentSet,
        input: &StepInput,
        turn: &Turn,
        _state: &mut LoopState,
    ) -> Result<ModelOutput, AgentError> {
        let first = match self.generate_model_output(components, input).await {
            Ok(output) => return Ok(output),
            Err(error) => error,
        };
        match first {
            AgentError::ContextTooLong(message) => {
                tracing::warn!(%message, "上下文超长：填账 + 就地压缩后重发一次");
                // 没有可用的 api 就压不成：按普通失败路径上抛
                let recovered = match input.api.as_ref() {
                    Some(api) => self
                        .context_manager
                        .compact(CompactMode::Recover, api.clone())
                        .await
                        .unwrap_or(false),
                    None => false,
                };
                if !recovered {
                    return Err(AgentError::ContextTooLong(message));
                }
                // 旧的组装产物已超长，必须重新组装
                let retry_input = self.prepare_step(turn).await?;
                self.broadcast_usage(components, &retry_input, None, None)
                    .await;
                self.generate_model_output(components, &retry_input).await
            }
            AgentError::StreamInterrupted { text, thinking } => {
                // 已生成的内容落盘保住，本轮以可恢复错误收尾：用户回「继续」即可接续。
                // 不自动重放，内容会重复
                self.record_interrupted_output(components, text, thinking)
                    .await?;
                Err(AgentError::ModelApiError(
                    "网络中断：本次已生成的内容已保留，回复「继续」可接续".to_string(),
                ))
            }
            error => Err(error),
        }
    }

    /// 文本与思考的聚合归 GenerationStream（finish / into_reply），循环只把
    /// 增量播给 sink
    async fn generate_model_output(
        &self,
        components: &ComponentSet,
        input: &StepInput,
    ) -> Result<ModelOutput, AgentError> {
        // api 从 StepInput 拿（step 级定格，不在每步现查）；None = 模型未注册，这里报错
        let api = input.api.clone().ok_or_else(|| {
            AgentError::ModelApiError(format!("模型 '{}' 未注册（无对应端点）", input.model))
        })?;
        // 有序 ContextEntry 只在请求边界投影一次，重试继续借用这份 wire 输入。
        let ProviderInput { system, messages } = ContextProjector.project(&input.context);
        let tool_defs = input.context.tool_set.defs();
        // 一次尝试 = 建流 + 读流，整体交给一个 retry：计数器只有一份
        // （建流失败与「流中断且尚无产出」都按底层错误的重试建议走）。
        // 建流内部再套一层 retry 的话，两层相乘最坏 36 次请求
        let failure = retry::retry(&self.retry_policy, || async {
            self.attempt_generation(components, &api, &system, &messages, tool_defs)
                .await
        })
        .await;
        failure.map_err(GenerationFailure::into_agent_error)
    }

    /// 一次生成尝试：建流、读流、收齐回复。失败按 GenerationFailure 分类，
    /// 「流中断且尚无产出」标成可重试，其余一律不重试
    async fn attempt_generation(
        &self,
        components: &ComponentSet,
        api: &Arc<dyn crate::model::ModelApi>,
        system: &str,
        messages: &[crate::model::vocabulary::ModelMessage],
        tool_defs: &[crate::model::ToolDef],
    ) -> Result<ModelOutput, GenerationFailure> {
        let mut stream = match api.stream_generation(system, messages, tool_defs).await {
            Ok(s) => s,
            Err(ModelApiError::ContextTooLong { message }) => {
                return Err(GenerationFailure::ContextTooLong(message));
            }
            Err(e) => return Err(GenerationFailure::Build(e)),
        };
        // 谁服务的只有建流的人知道：流上带着，内核只读
        let served_endpoint = stream.endpoint().map(str::to_string);

        let mut stream_error: Option<ModelApiError> = None;
        let mut stream_ended = false;

        loop {
            tokio::select! {
                // 用户 Ctrl+C：立即中断流式（不等流结束）。
                // 否则 agent 在 await LLM 流期间不响应取消，要等整段生成完才停，看起来像"没真正中断"
                _ = self.cancel.cancelled() => {
                    break;
                }
                event_result = stream.next() => {
                    let Some(event_result) = event_result else {
                        stream_ended = true;
                        break;
                    };
                    match event_result {
                        Ok(GenerationEvent::TextDelta { text }) => {
                            if !text.is_empty() {
                                components
                                    .sink
                                    .emit(AgentUpdate::TextDelta { text })
                                    .await;
                            }
                        }
                        Ok(GenerationEvent::ThinkingDelta { text }) => {
                            components
                                .sink
                                .emit(AgentUpdate::ThinkingDelta { text })
                                .await;
                        }
                        Ok(_) => {}
                        // 流中断先记下错误，循环外按「有无产出」决定：
                        // 无产出整请求重试，有产出保全收尾
                        Err(e) => {
                            stream_error = Some(e);
                            break;
                        }
                    }
                }
            }
        }

        // 正常读完：finish 把该收的收齐（流已到头，不再 poll）；
        // 取消 / 出错：就地取「到此刻为止」的部分，不再读流
        let reply = if stream_ended {
            stream.finish().await.map_err(GenerationFailure::ModelApi)?
        } else {
            stream.into_reply()
        };

        let Some(e) = stream_error else {
            return Ok(ModelOutput {
                text_response: reply.text,
                thinking: reply.thinking,
                thinking_signature: reply.thinking_signature,
                tool_calls: reply
                    .tool_calls
                    .into_iter()
                    .map(|call| PendingToolCall {
                        id: call.id,
                        name: call.name,
                        args_json: call.arguments,
                        name_note: None,
                    })
                    .collect(),
                usage: reply.usage,
                endpoint: served_endpoint,
            });
        };
        // 流中断：已有产出不重放——内容会重复、界面撕裂；保全后由 run 层
        // 落盘收尾。
        // 尚无产出按可重试处理，整请求重来（对用户无感）
        if !reply.text.is_empty() || !reply.thinking.is_empty() {
            return Err(GenerationFailure::PartialOutput {
                text: reply.text,
                thinking: reply.thinking,
            });
        }
        Err(GenerationFailure::EmptyStream(e))
    }

    /// 断流保全：把已经生成的内容交业务落记录（签名随流断开没拿到，
    /// 按无签名落盘），回来进上下文，回传时走空签名形态
    async fn record_interrupted_output(
        &self,
        components: &ComponentSet,
        text: String,
        thinking: String,
    ) -> Result<(), AgentError> {
        let message = components
            .recorder
            .interrupted_output(text, thinking)
            .await?;
        self.context_manager.append(vec![message]).await;
        Ok(())
    }

    // ─── 跑工具 ────────────────────────────────────────────────────────────

    /// 执行这一步的工具调用，按调用顺序排好，记统计并落账。连续几步全部失败时
    /// 先把失败结果落库再终止，模型能看到为什么失败
    async fn run_tool_calls(
        &self,
        turn: &Turn,
        output: &ModelOutput,
        input: &StepInput,
        state: &mut LoopState,
    ) -> Result<(), AgentError> {
        let tool_set = &input.context.tool_set;
        let results = turn
            .tool_runner
            .run(&output.tool_calls, &self.scope_id, tool_set)
            .await;
        // 并发执行的结果按完成先后返回；协议要求结果按调用的原始顺序排列
        let results = reorder_tool_results(results, &output.tool_calls);
        // 正文已经是本会话落盘产物的结果不能再落盘（判据在 ToolResult 的
        // from_artifact 字段）；其余结果加起来超出预算时落盘
        let spillable: Vec<bool> = results.iter().map(|o| !o.result.from_artifact).collect();
        let context_budget_tokens = turn.model.context_budget_tokens;
        let names = call_names(&results, &output.tool_calls);
        let results = enforce_batch_budget(
            results,
            turn.components.artifacts.as_ref(),
            &spillable,
            context_budget_tokens,
        )
        .await;
        let stats: Vec<(&str, bool)> = results
            .iter()
            .zip(&names)
            .map(|(outcome, name)| (*name, outcome.result.is_error()))
            .collect();
        turn.components.stats.record_tools(&stats);

        // 连续失败保护只数 Fault，也就是工具没干成。权限拒绝是正常把关，命令失败
        // 这类结果不好模型会据此换招，都不该被误杀
        let all_failed = !results.is_empty() && results.iter().all(|o| o.result.outcome.is_fault());
        state.failure.consecutive_failures = if all_failed {
            state.failure.consecutive_failures + 1
        } else {
            0
        };
        if state.failure.consecutive_failures >= MAX_CONSECUTIVE_TOOL_FAILURES {
            self.record_tool_results(&turn.components, results).await?;
            return Err(AgentError::ModelApiError(format!(
                "已停止：连续 {} 步工具调用全部失败（模型可能陷入错误循环）",
                MAX_CONSECUTIVE_TOOL_FAILURES
            )));
        }
        self.record_tool_results(&turn.components, results).await
    }

    async fn record_tool_results(
        &self,
        components: &ComponentSet,
        results: Vec<ToolCallOutcome>,
    ) -> Result<(), AgentError> {
        let facts: Vec<ToolResultFact> = results
            .iter()
            .map(|o| ToolResultFact {
                call_id: o.id.clone(),
                outcome: o.result.clone(),
            })
            .collect();
        let message = components.recorder.tool_results(&facts).await?;
        self.context_manager.append(vec![message]).await;
        // 每个结果发事件：summary 是工具给的界面摘要（客户端只管画），
        // result_summary 是截断的内容（见 tool_call_end_summary）。事实已
        // 落盘、事件后发：补发时从消息记录重建这一条，取到的就是这次的结果
        for o in results {
            components
                .sink
                .emit(AgentUpdate::ToolCallEnd {
                    id: o.id,
                    result_summary: tool_call_end_summary(
                        &o.result.content,
                        o.result.is_error(),
                        o.result.artifact.as_ref(),
                    ),
                    summary: o.summary,
                    is_error: o.result.is_error(),
                })
                .await;
        }
        Ok(())
    }
    ///（取消分支见 run_steps）。
    /// 取消补配对：流式输出被取消时，assistant 消息里的 tool_use 可能已经
    /// 落盘，但工具没有执行。给每个未执行的调用补一条「已取消」的错误
    /// tool_result 落盘。
    /// Anthropic 系协议要求两者一一配对，缺了下次请求直接被端点拒绝
    ///（取消分支见 run_steps）。
    async fn record_cancelled_tool_results(
        &self,
        components: &ComponentSet,
        tool_calls: &[PendingToolCall],
    ) -> Result<(), AgentError> {
        let facts: Vec<ToolResultFact> = tool_calls
            .iter()
            .map(|tc| ToolResultFact {
                call_id: tc.id.clone(),
                outcome: ToolResult::error(components.prompt.cancelled_tool_result()),
            })
            .collect();
        let message = components.recorder.tool_results(&facts).await?;
        self.context_manager.append(vec![message]).await;
        Ok(())
    }

    // ─── 收工 ──────────────────────────────────────────────────────────────

    /// 一批里有一个结构坏调用，整批（含合法的）都不执行、请模型重发：若先执行
    /// 合法的那几条，模型重发时它们会再跑一遍——合法调用可能已经改了工作区，
    /// 重复执行就是重复副作用。连续太多次就终止
    async fn reject_malformed_calls(
        &self,
        components: &ComponentSet,
        malformed: &[String],
        state: &mut LoopState,
    ) -> Result<(), AgentError> {
        state.failure.invalid_calls += 1;
        if state.failure.invalid_calls >= MAX_INVALID_TOOL_CALL_NUDGES {
            return Err(AgentError::ModelApiError(format!(
                "模型连续 {} 次返回不完整的工具调用，最后错误：{}",
                MAX_INVALID_TOOL_CALL_NUDGES,
                malformed.join("；")
            )));
        }
        let notice = AgentMessage::notice(
            MessageSender::new("runtime-nudge"),
            components
                .prompt
                .tool_calls_incomplete(&malformed.join("；")),
        );
        self.record_notice(components, notice).await?;
        components
            .sink
            .emit(AgentUpdate::SystemNotice {
                text: "工具参数不完整，已丢弃本批调用并请求模型重试".to_string(),
            })
            .await;
        Ok(())
    }

    /// 模型没有再调用工具，看这一轮能不能结束。三件事会让它继续跑：子 agent 还没
    /// 回报、Stop hook 不让停（同一个 Turn 接着跑）、结束前又排进了新输入（下一个 Turn）。
    /// 落定时返回 Settled
    async fn try_to_finish(
        &self,
        components: &ComponentSet,
        phase: &mut LoopPhase,
        state: &mut LoopState,
    ) -> Result<StepFlow, AgentError> {
        if self.needs_report_nudge(components, state).await? {
            return Ok(StepFlow::Continue);
        }
        if self.stop_hook_blocks(components, state).await? {
            return Ok(StepFlow::Continue);
        }
        // 判空与落定必须在同一把锁内：先判空、后落定之间进来的 steer 没有人再取
        let leftover = {
            let mut runtime = self.runtime.lock().await;
            let leftover = runtime.inbox.drain();
            if leftover.is_empty() {
                runtime.inbox.finish_request();
                runtime.set_state(AgentRunState::Settled);
            }
            leftover
        };
        if !leftover.is_empty() {
            self.record_claimed_inputs(components, leftover).await?;
            // 新输入可能换了模型、换组件可能改了工具面：下一个 Turn 重新拍快照、重新解析
            return Ok(StepFlow::NextTurn);
        }
        self.advance_phase(components, phase, LoopPhase::Completed)
            .await?;
        self.finish_completed(components, RunOutcome::Completed)
            .await;
        Ok(StepFlow::Settled)
    }

    /// 子 agent 结束前必须回报，没回报就催一次并继续。等后台任务时允许先结束，
    /// 完成通知会把它唤醒。催有上限：模型坚持不回报时放行并留痕，比一轮轮空转划算
    async fn needs_report_nudge(
        &self,
        components: &ComponentSet,
        state: &mut LoopState,
    ) -> Result<bool, AgentError> {
        if self.runtime.lock().await.agent_id.is_none()
            || state.failure.report_nudges >= MAX_REPORT_NUDGES
        {
            return Ok(false);
        }
        if self.runtime.lock().await.sent_to_main_this_run()
            || self.has_running_background_tasks(components).await
        {
            return Ok(false);
        }
        state.failure.report_nudges += 1;
        // 发送者用专属名而不是 system：投影层按「Notice 且非 system」隐藏机器催促，
        // 它是对模型的私话，不进对话流
        let nudge = AgentMessage::notice(
            MessageSender::new("runtime-nudge"),
            components.prompt.nudge_stalled(),
        );
        self.record_notice(components, nudge).await?;
        Ok(true)
    }

    /// Stop hook 是「测试不过不许停」的闸门：拒绝就带着理由继续。连续拒绝到上限后
    /// 放行并广播，闸门有效但不把会话锁死
    async fn stop_hook_blocks(
        &self,
        components: &ComponentSet,
        state: &mut LoopState,
    ) -> Result<bool, AgentError> {
        let hooks = components.hooks.get();
        if !hooks.has_hooks_for(crate::agent::hook::HookEvent::Stop) {
            return Ok(false);
        }
        let cwd = self
            .runtime
            .lock()
            .await
            .working_dir
            .to_string_lossy()
            .into_owned();
        let payload = serde_json::json!({
            "event": "stop",
            "session_id": self.scope_id,
            "cwd": cwd,
        });
        let outcome = hooks
            .run(crate::agent::hook::HookEvent::Stop, None, &payload)
            .await;
        if let crate::agent::hook::HookDecision::Block(reason) = outcome.decision {
            state.failure.stop_denials += 1;
            if state.failure.stop_denials <= MAX_STOP_DENIALS {
                let text = components.prompt.stop_hook_block(&reason);
                // 它是循环对模型的私话，不是人说的：与催报告、工具面变化同一种消息
                self.record_notice(
                    components,
                    AgentMessage::notice(MessageSender::new("runtime-nudge"), text),
                )
                .await?;
                return Ok(true);
            }
            components
                .sink
                .emit(AgentUpdate::SystemNotice {
                    text: format!("Stop hook 连续拒绝 {MAX_STOP_DENIALS} 次，强制结束"),
                })
                .await;
        }
        Ok(false)
    }

    /// 落定公共段（完成/取消/失败共用）。差异由三个包装表达，这里只有一份流程
    ///
    /// 收口信号不在这里挑：一轮的终态在 RunEnded 里已经写下，事件从同一个
    /// 字段派生，所以成功、取消、失败发出去的必然是同一个 RunSettled，只有
    /// outcome 不同。
    /// 让每条路径各自带一个事件进来，等于把「什么算收口」的判断散回调用点：
    /// 失败路径只发 Error 不发收口信号，客户端只能等事件流关闭才知道这一轮结束了
    async fn settle_run(
        &self,
        components: &ComponentSet,
        run: RunEnded,
        state: AgentRunState,
        stat: RunStat,
    ) {
        let outcome = run.outcome;
        if let Err(error) = components.recorder.run_ended(run).await {
            tracing::warn!(%error, "RunEnded 写入失败");
        }
        {
            // 一次锁内双操作，不留中间态窗口
            let mut rt = self.runtime.lock().await;
            rt.inbox.finish_request();
            rt.set_state(state);
        }
        components
            .sink
            .emit(AgentUpdate::RunSettled { outcome })
            .await;
        let stats = components.stats.as_ref();
        match stat {
            RunStat::Completed => stats.record_completed(),
            RunStat::Cancelled => stats.record_cancelled(),
            RunStat::Failed => stats.record_error(),
        }
    }

    /// 失败落定：先广播 Error（出了什么事），再走公共落定段（这一轮结束了）；
    /// 错误原样返回，文案直达调用方
    ///
    /// 两个事件职责不重叠：Error 是内容，RunSettled 是收口信号。失败因此和
    /// 成功、取消一样只有一个收口出口，客户端不必再判断「Error 算不算结束」
    async fn settle_failed(&self, components: &ComponentSet, err: AgentError) -> AgentError {
        let message = err.to_string();
        components
            .sink
            .emit(AgentUpdate::Error {
                message: message.clone(),
            })
            .await;
        self.settle_run(
            components,
            RunEnded {
                outcome: RunOutcome::Failed,
                error: Some(message),
                at: crate::agent::time::now_iso(),
            },
            AgentRunState::Error,
            RunStat::Failed,
        )
        .await;
        err
    }

    /// 落定（完成/取消共用）。终止判定（try_to_finish）已把「队列判空 +
    /// 置 Settled」放在同一把锁内完成，这里的置位是幂等的第二道；
    /// 取消路径没有队列判定，靠这里的置位收尾
    async fn finish_completed(&self, components: &ComponentSet, outcome: RunOutcome) {
        self.settle_run(
            components,
            RunEnded {
                outcome,
                error: None,
                at: crate::agent::time::now_iso(),
            },
            AgentRunState::Settled,
            match outcome {
                RunOutcome::Cancelled => RunStat::Cancelled,
                _ => RunStat::Completed,
            },
        )
        .await;
    }

    // ─── 算账 ──────────────────────────────────────────────────────────────

    /// 记这一步的用量。有服务商回报就拿它校准估算、计入统计与预算；占用照样广播，
    /// 取自估算值，否则新会话第一步在界面上永远看不到占用
    async fn account_usage(
        &self,
        components: &ComponentSet,
        output: &ModelOutput,
        input: &StepInput,
        state: &mut LoopState,
    ) -> Result<(), AgentError> {
        // 空 usage 对象（兼容代理会回）不算回报：当成真的 0 会把本地估算冲掉
        let reported = output.usage.as_ref().copied().filter(has_any);
        if let Some(usage) = reported {
            self.context_manager.record_usage(usage).await;
            components
                .stats
                .record_tokens(usage.input_tokens as u64, usage.output_tokens as u64);
        }
        state.budget.used += reported.map_or(0, |u| (u.input_tokens + u.output_tokens) as u64);
        if let Some(cap) = state.budget.cap
            && state.budget.used > cap
        {
            if !state.budget.exhausted {
                state.budget.exhausted = true;
                let notice = AgentMessage::notice(
                    MessageSender::new("runtime-nudge"),
                    components.prompt.budget_exceeded(cap),
                );
                self.record_notice(components, notice).await?;
                components
                    .sink
                    .emit(AgentUpdate::SystemNotice {
                        text: format!(
                            "已到单次 Run token 预算上限（{cap}），已请模型收尾并交回进度"
                        ),
                    })
                    .await;
            } else if state.budget.used > cap.saturating_mul(3) / 2 {
                return Err(AgentError::BudgetExceeded { cap });
            }
        }
        self.broadcast_usage(components, input, reported, output.endpoint.clone())
            .await;
        // 用量刚校准完最准：过了压缩线就在下一个 step 边界应用
        self.trigger_background_compaction(input.api.as_ref()).await;
        Ok(())
    }

    /// 触发点的后台压缩：模型未注册就不触发；实现承诺这一档不报错，报了就是
    /// 实现的 bug，留痕不中断
    async fn trigger_background_compaction(&self, api: Option<&Arc<dyn crate::model::ModelApi>>) {
        let Some(api) = api else {
            return;
        };
        if let Err(reason) = self
            .context_manager
            .compact(CompactMode::Background, api.clone())
            .await
        {
            tracing::warn!(%reason, "后台压缩触发失败（实现承诺这一档不报错）");
        }
    }

    /// 广播上下文占用（估算 + 校准后的唯一真数，口径只有一处）。两个调用点：
    /// 请求发出前（让占用立刻跟上本步组装后的样子，此时没有回报）与本步
    /// 完成后（带上服务商回报与端点）
    async fn broadcast_usage(
        &self,
        components: &ComponentSet,
        input: &StepInput,
        reported: Option<Usage>,
        endpoint: Option<String>,
    ) {
        let snap = self.context_manager.usage().await;
        components
            .sink
            .emit(AgentUpdate::Usage {
                model: input.model.clone(),
                endpoint,
                context_used: snap.used,
                context_max: snap.max,
                compact: snap.compact,
                by_kind: snap.by_kind,
                report: reported,
            })
            .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::agent::events::event_stream::AgentEventStream;
    use crate::agent::hook::{Hook, HookEvent};
    use crate::agent::inbox::DeliveryTiming;
    use crate::agent::message::AgentMessage;
    use crate::agent::runtime::ContextHandle;
    use crate::agent::runtime::component_set::ComponentHandle;

    use crate::agent::tools::ToolResult;

    use crate::model::{GenerationEventStream, ModelApiError};
    use crate::tests::{ScriptedProvider, call_stream, reply_stream};

    /// 流中断包成 Retryable：重不重试、等多久都听底层错误的（同一条策略），
    /// 已有产出的中断与超长一律不重试
    #[test]
    fn stream_interruption_follows_the_underlying_retry_hints() {
        use crate::model::retry::Retryable;

        let rate_limited =
            GenerationFailure::EmptyStream(crate::model::rate_limit_error(Some("7")));
        assert!(rate_limited.is_retryable(), "429 可重试");
        assert_eq!(
            rate_limited.retry_after(),
            Some(std::time::Duration::from_secs(7)),
            "服务端建议的等待要透传"
        );

        let unauthorized =
            GenerationFailure::EmptyStream(crate::model::api_error(401, "bad key".to_string()));
        assert!(!unauthorized.is_retryable(), "鉴权错误不该重发");

        let partial = GenerationFailure::PartialOutput {
            text: "写了一半".into(),
            thinking: String::new(),
        };
        assert!(!partial.is_retryable(), "已有产出的中断不重放");
    }

    #[test]
    fn tool_result_event_includes_artifact_reference() {
        let mut result = ToolResult::ok("preview");
        result.artifact = Some(crate::model::vocabulary::ToolArtifactRef {
            path: "/tmp/tool-result.txt".into(),
            original_bytes: 42_000,
        });

        let summary =
            tool_call_end_summary(&result.content, result.is_error(), result.artifact.as_ref());

        assert!(summary.contains("preview"));
        assert!(summary.contains("/tmp/tool-result.txt"));
        assert!(summary.contains("42000 bytes"));
    }

    // ─── 事件出口：循环发出的每一条都经 sink ──────────────────

    /// 记录型事件流：真 AgentEventStream 加一个早在建流时就挂上的订阅者。
    /// send 同步进广播，run 返回时接收端缓冲里就是全部事件，take_updates 用
    /// try_recv 排空即可，不必靠订阅任务排时序
    struct RecordingStream {
        stream: Arc<AgentEventStream>,
        events: std::sync::Mutex<
            tokio::sync::broadcast::Receiver<crate::agent::events::event_stream::SequencedUpdate>,
        >,
    }

    impl Default for RecordingStream {
        fn default() -> Self {
            let stream = Arc::new(AgentEventStream::new("test-session", "main"));
            Self {
                events: std::sync::Mutex::new(stream.subscribe()),
                stream,
            }
        }
    }

    impl RecordingStream {
        fn stream(&self) -> Arc<AgentEventStream> {
            self.stream.clone()
        }

        fn take_updates(&self) -> Vec<AgentUpdate> {
            use tokio::sync::broadcast::error::TryRecvError;
            let mut receiver = self.events.lock().unwrap_or_else(|e| e.into_inner());
            let mut updates = Vec::new();
            loop {
                match receiver.try_recv() {
                    Ok(event) => updates.push(event.update),
                    Err(TryRecvError::Empty | TryRecvError::Closed) => break,
                    // 慢了一拍只丢最早的；用例的事件量远小于缓冲，到这里说明夹具要改
                    Err(TryRecvError::Lagged(dropped)) => {
                        panic!("记录型事件流落后了 {dropped} 条：用例的事件量超过了广播缓冲")
                    }
                }
            }
            updates
        }
    }

    /// 事件种类（带关键载荷）：断言顺序时一眼看得出是哪一条
    fn kind(update: &AgentUpdate) -> String {
        match update {
            AgentUpdate::TextDelta { .. } => "TextDelta".to_string(),
            AgentUpdate::ThinkingDelta { .. } => "ThinkingDelta".to_string(),
            AgentUpdate::InputQueued { .. } => "InputQueued".to_string(),
            AgentUpdate::InputClaimed { .. } => "InputClaimed".to_string(),
            AgentUpdate::ToolCallBegin { .. } => "ToolCallBegin".to_string(),
            AgentUpdate::ToolProgress { .. } => "ToolProgress".to_string(),
            AgentUpdate::ToolCallEnd { .. } => "ToolCallEnd".to_string(),
            AgentUpdate::PermissionRequired { .. } => "PermissionRequired".to_string(),
            AgentUpdate::StepProgress { step } => format!("StepProgress({step})"),
            AgentUpdate::PhaseChanged { phase } => format!("PhaseChanged({phase:?})"),
            AgentUpdate::Usage { .. } => "Usage".to_string(),
            AgentUpdate::SystemNotice { .. } => "SystemNotice".to_string(),
            AgentUpdate::UserQuestionRequired { .. } => "UserQuestionRequired".to_string(),
            AgentUpdate::LoopEnd => "LoopEnd".to_string(),
            AgentUpdate::RunSettled { outcome } => format!("RunSettled({outcome:?})"),
            AgentUpdate::Error { .. } => "Error".to_string(),
        }
    }

    /// 能真跑一轮的 loop 夹具：脚本化假模型 + 真实工具箱 + 记录型出口
    struct LoopRig {
        scope_id: String,
        runtime: Arc<Mutex<crate::agent::runtime::AgentRuntime>>,
        /// 组件集的共享句柄：与 runtime 里的同一个，钩子热替换经它
        components: ComponentHandle,
        cancel: tokio_util::sync::CancellationToken,
        context_manager: ContextHandle,
        recorder: Arc<RecordingStream>,
    }

    impl LoopRig {
        fn loop_runner(&self) -> AgentLoop {
            AgentLoop::new(
                self.scope_id.clone(),
                self.components.clone(),
                self.cancel.clone(),
                self.context_manager.clone(),
                self.runtime.clone(),
            )
        }

        /// 取走至今记录的全部事件（断言之间清空，两轮互不掺和）
        fn recorded_kinds(&self) -> Vec<String> {
            self.recorder.take_updates().iter().map(kind).collect()
        }
    }

    /// 返回的工作目录必须绑到变量上活到用例结尾（见下 call site）
    async fn loop_rig(
        script: Vec<Result<GenerationEventStream, ModelApiError>>,
    ) -> (LoopRig, tempfile::TempDir) {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let provider = Arc::new(ScriptedProvider::new(script));
        let selector = crate::tests::TestSelector::with("mock-1", provider);
        let recorder = Arc::new(RecordingStream::default());
        let sink = recorder.stream();
        let mut components = ComponentSet::new(
            Arc::new(selector),
            Arc::new(crate::tests::TestContextFactory),
            Arc::new(crate::tests::TestPrompt::default()),
        );
        components.sink = sink;
        components.recorder = Arc::new(crate::tests::NoopRecorder);
        let runtime = Arc::new(Mutex::new(crate::tests::test_runtime(
            components,
            dir.path(),
        )));
        {
            let mut rt = runtime.lock().await;
            rt.inbox.enqueue(crate::agent::inbox::PendingMessage {
                id: "input-1".to_string(),
                input: crate::agent::inbox::QueuedInput {
                    message: AgentMessage::user("你好"),
                    priority: 1,
                    timing: DeliveryTiming::NextStep,
                    origin: crate::agent::inbox::InputOrigin {
                        kind: "user".into(),
                        id: None,
                        display_name: None,
                    },
                },
            });
        }
        let (cancel, context_manager) = {
            let rt = runtime.lock().await;
            (rt.cancel.clone(), rt.context_manager.clone())
        };
        let components = runtime.lock().await.components.clone();
        (
            LoopRig {
                scope_id: "sink-order".to_string(),
                runtime,
                components,
                cancel,
                context_manager,
                recorder,
            },
            dir,
        )
    }

    /// 循环发出的每一种事件都经 sink，且顺序与逐条广播一致：一轮里从 claim
    /// 到落定的全部信号按发生序到达；失败路径（Error → RunSettled）同样不漏
    #[tokio::test]
    async fn every_loop_event_reaches_the_sink_in_emission_order() {
        let (rig, _dir) = loop_rig(vec![
            // 半截 JSON：整批丢弃，请模型重发（SystemNotice）
            call_stream("current_time", "{\""),
            // 合法调用：工具真跑（ToolCallBegin / ToolCallEnd / LoopEnd）
            call_stream("current_time", "{}"),
            // 最终回答（ThinkingDelta / TextDelta）
            reply_stream("想一想", "完成了"),
            // 第二轮：建立即失败（StreamParse 不可重试，不拖退避）
            Err(ModelApiError::StreamParse("mock 建立失败".to_string())),
        ])
        .await;

        rig.loop_runner().run().await.expect("第一轮正常收尾");
        assert_eq!(
            rig.recorded_kinds(),
            vec![
                "InputClaimed",
                "PhaseChanged(PreparingStep)",
                "Usage",
                "StepProgress(0)",
                "PhaseChanged(GeneratingModel)",
                "Usage",
                "SystemNotice",
                "Usage",
                "StepProgress(1)",
                "PhaseChanged(GeneratingModel)",
                "Usage",
                "PhaseChanged(ExecutingTools)",
                "ToolCallBegin",
                "ToolCallEnd",
                "LoopEnd",
                "PhaseChanged(PreparingStep)",
                "Usage",
                "StepProgress(2)",
                "PhaseChanged(GeneratingModel)",
                "ThinkingDelta",
                "TextDelta",
                "Usage",
                "PhaseChanged(Completed)",
                "RunSettled(Completed)",
            ]
        );

        let result = rig.loop_runner().run().await;
        assert!(result.is_err(), "模型建立失败：这一轮以错误收尾");
        assert_eq!(
            rig.recorded_kinds(),
            vec![
                "PhaseChanged(PreparingStep)",
                "Usage",
                "StepProgress(0)",
                "PhaseChanged(GeneratingModel)",
                "PhaseChanged(Failed)",
                "Error",
                "RunSettled(Failed)",
            ]
        );
    }

    /// 钩子句柄换内容后下一轮生效：第一轮没有 Stop hook 照常收尾；换上一条
    /// 「不许停」的 Stop hook 后，第二轮收尾被拦、带着理由继续，连拒到上限才放行
    #[tokio::test]
    async fn replaced_hooks_take_effect_on_the_next_run() {
        let (rig, _dir) = loop_rig(vec![
            reply_stream("", "第一轮收尾"),
            reply_stream("", "被拦一次"),
            reply_stream("", "被拦两次"),
            reply_stream("", "被拦三次"),
            reply_stream("", "放行"),
        ])
        .await;

        rig.loop_runner().run().await.expect("第一轮正常收尾");
        assert!(
            !rig.recorded_kinds()
                .iter()
                .any(|kind| kind == "SystemNotice"),
            "没有 Stop hook 的那一轮不会出现拦截通知"
        );

        load(&rig.components)
            .hooks
            .replace(Arc::new(crate::agent::hook::HookEngine::new(vec![Hook {
                event: HookEvent::Stop,
                // 退出码 2 = 给模型的阻塞错误；cmd /C 与 sh -c 都认
                command: "exit 2".into(),
                applies: None,
            }])));
        rig.loop_runner()
            .run()
            .await
            .expect("连拒到上限后放行，第二轮仍以完成收尾");

        // 三次拒绝各往上下文注入一条带理由的通知（TestPrompt 的可辨认 token），
        // 不发事件；第四次放行并广播一条 SystemNotice
        let injected = rig
            .context_manager
            .messages()
            .await
            .iter()
            .filter(|message| {
                message
                    .text_content()
                    .is_some_and(|text| text.contains("<stop-hook-block"))
            })
            .count();
        assert_eq!(injected, 3, "三次拒绝各注入一条带理由的通知");
        let broadcasts = rig
            .recorded_kinds()
            .into_iter()
            .filter(|kind| kind == "SystemNotice")
            .count();
        assert_eq!(broadcasts, 1, "第四次放行并广播一次");
    }
}
