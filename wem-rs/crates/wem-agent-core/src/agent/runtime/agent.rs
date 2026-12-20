//! AgentRuntime — 执行实体（「agent」在代码里的对应物）
//!
//! 每个活跃 agent 一个实例：身份（id）、出生档案里不算组件的数（工作目录、预算、
//! 工具名单、身份段覆盖）、运行状态（state/pending_interaction/cancel）都住这里；
//! 差异只在出生时填不同字段，执行（run）完全复用。
//!
//! 组件经 ComponentSet 注入（模型路由 / 上下文工厂 / 文案 / 工具箱 / 执行资源 / 钩子 /
//! 统计 / 事件流 / 记录器），运行时持它的共享句柄：每个 Turn 开始拍一张快照，Turn 内
//! 稳定，Turn 间可换（换的规则在 Agent 句柄上）。crate 外只经 Agent::assemble 出生。
//!
//! 数据侧的消息记录在上层（历史可重放重建）；作用域关联键不挂这里——归属由上层
//! 持有本对象表达，落盘键（流 id）是 AgentLoop 的字段；user_context 归
//! ContextManager（环境层），这里不重复持有。成员组织（谁跟谁同一个作用域）
//! 也归上层——AgentRuntime 是纯执行实体，不管组织。

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

use super::component_set::{ComponentHandle, load};
use super::interaction_slot::InteractionSlot;
use super::profile::AgentProfile;
use super::request_ledger::RequestLedger;

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::agent::events::AgentUpdate;
use crate::agent::inbox::DeliveryTiming;
use crate::agent::permission::PermissionEngine;
use crate::agent::runtime::loop_runner::AgentLoop;
use crate::agent::tools::EventSink;

use super::{ContextHandle, ContextManagerInit, ContextPolicy, UserContext};
use crate::agent::tools::question::{Question, QuestionReply};

// ─── 运行状态与待处理交互 ─────────────────────────────────────

/// 一个 Agent 当前 Run 的执行状态
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentRunState {
    Idle,
    Running,
    WaitingForUser,
    /// 一轮的收尾态（正常完成 / 取消共用：取消也是「这一轮结束了」，
    /// 与 RunOutcome::Cancelled 的区分由 RunEnded 事件携带）
    Settled,
    Error,
}

impl AgentRunState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::WaitingForUser => "waiting_for_user",
            Self::Settled => "settled",
            Self::Error => "error",
        }
    }
}

/// 合法迁移表。除了表里列出的，其余组合都算非法（只留痕，不拦下）：
/// 一轮从 Idle 起跑，Running 期间可能等用户，收尾落在 Settled/Error，
/// 而任何终态都能再起下一轮或回到 Idle
pub(crate) fn transition_is_legal(from: AgentRunState, to: AgentRunState) -> bool {
    use AgentRunState::{Error, Idle, Running, Settled, WaitingForUser};
    if from == to {
        return true;
    }
    matches!(
        (from, to),
        (Idle, Running)
            | (Running, WaitingForUser)
            | (Running, Settled)
            | (Running, Error)
            | (Running, Idle)
            | (WaitingForUser, Running)
            | (WaitingForUser, Settled)
            | (WaitingForUser, Error)
            | (WaitingForUser, Idle)
            | (Settled, Running)
            | (Settled, Idle)
            | (Error, Running)
            | (Error, Idle)
    )
}

/// 一次待批的工具调用：用户要看到的全部事实。
/// 回执通道不在这里——它是运行时与 AgentLoop 之间的事，不是这条事实的一部分
#[derive(Debug, Clone)]
pub struct ApprovalRequest {
    /// 本次审批的全局唯一 id；与 PermissionRequired 事件及回执参数一致
    pub approval_id: String,
    pub tool_name: String,
    pub args: serde_json::Value,
    pub message: String,
    pub reason: crate::agent::permission::DecisionReason,
    pub suggestions: Vec<crate::agent::permission::RuleUpdate>,
}

/// 一次待答的提问（ask_user）：问什么，以及非阻塞问题的自动解决窗口
#[derive(Debug, Clone)]
pub struct QuestionRequest {
    pub questions: Vec<Question>,
    pub auto_resolution_ms: Option<u64>,
}

/// 当前 Run 等待用户处理的唯一交互：事实 + 回执通道。
///
/// 审批和提问共用同一个等待槽，避免两个 Option 同时存在。事实（*Request）
/// 是可克隆的那一面：快照投影读它，回执通道不进快照
pub enum PendingInteraction {
    Approval {
        request: ApprovalRequest,
        reply: tokio::sync::oneshot::Sender<crate::agent::permission::ApprovalDecision>,
    },
    Question {
        /// 回执 = 每问的答案（按 id 映射；选中索引 + 「其它」自由文本）+ 结束原因
        reply: tokio::sync::oneshot::Sender<QuestionReply>,
        request: QuestionRequest,
    },
}

/// 待投递的消息：入队形状（内容 / 优先级 / 时机 / 来源事实）+ 入队账 id。
/// 所有来源共用这一条队列（统一管理），投递点只有一个（step 边界）
#[derive(Debug, Clone)]
pub struct PendingMessage {
    /// 入队账（InputQueued）的 id——出队对账与崩溃恢复重投的凭据
    pub id: String,
    /// 排队区的条目形状（内核只认内容 / 优先级 / 时机 / 来源事实）
    pub input: crate::agent::inbox::QueuedInput,
}

/// 一次投递请求：要投的消息 + 它的投递参数
pub struct Delivery {
    /// 排队区的条目形状：业务把来源翻好（优先级 / 时机 / 来源事实）再交进来
    pub input: crate::agent::inbox::QueuedInput,
    /// 用户请求的幂等键（仅用户消息带；起轮时记账用）
    pub request_id: Option<String>,
    /// 起轮后的完成回调（子 agent 回待机用；主 agent 无）
    pub on_done: Option<DoneCallback>,
    /// 本次投递若真正起 Run，则由执行任务接管的会话读租约。忙时只入队，
    /// 租约在函数返回时释放；空闲起轮时移动到后台任务，直到 loop 与回调
    /// 都结束才释放。这样 destroy 的写租约等待的是执行本身。
    pub run_lease: Option<WorkLease>,
    /// 空闲时要不要起一轮。false = 只入队（如任务进度报告：
    /// 内容不丢，等下次本来就要动起来的 step 边界）
    pub wake: bool,
}

/// 投递结果：调用方据此决定要不要提示用户「已排队」
#[derive(Debug)]
pub enum Delivered {
    /// 忙：已入队，等投递边界（位次 1-based）
    Queued(usize),
    /// 空闲：已起一轮（这条随本轮带上）
    Started(RunHandle),
    /// 同一 request_id 的那一轮正在跑：不入队、不起轮。重试方订阅本 agent
    /// 的事件流即可收到那一轮的结果
    InFlight,
    /// 同一 request_id 的那一轮已经处理完：不入队、不起轮
    AlreadyProcessed,
}

/// 实际执行或持久维护操作的会话读租约，同时计入会话的 active work。
pub struct WorkLease {
    guard: Option<tokio::sync::OwnedRwLockReadGuard<()>>,
    active_work: Arc<std::sync::atomic::AtomicUsize>,
}

impl WorkLease {
    pub fn new(
        guard: tokio::sync::OwnedRwLockReadGuard<()>,
        active_work: Arc<std::sync::atomic::AtomicUsize>,
    ) -> Self {
        active_work.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        Self {
            guard: Some(guard),
            active_work,
        }
    }
}

impl Drop for WorkLease {
    fn drop(&mut self) {
        drop(self.guard.take());
        self.active_work
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
    }
}

/// 已启动的一轮执行。可被 cancel / release 同时等待。
#[derive(Debug, Clone)]
pub struct RunHandle {
    done: tokio::sync::watch::Receiver<bool>,
}

impl RunHandle {
    /// 这一轮是否已经收尾（非阻塞）。空闲休眠扫描用它筛候选：等待语义会把
    /// 整轮扫描钉在第一个候选上，而 run 句柄在正常收尾后不会从成员表清掉
    pub fn is_done(&self) -> bool {
        *self.done.borrow()
    }

    pub async fn wait(mut self) {
        if *self.done.borrow() {
            return;
        }
        // watch 发送端已丢 = 这一轮已经收尾，等不到变化正是结束
        let _ = self.done.changed().await;
    }
}

/// 已准备好的 Run。到这里所有 await 都已完成；spawn 是纯同步提交点。
pub struct PreparedRun {
    runtime: Arc<Mutex<AgentRuntime>>,
    loop_runner: AgentLoop,
    scope_id: String,
    generation: u64,
    cancellation_probe: CancellationToken,
    on_done: Option<DoneCallback>,
    work_lease: Option<WorkLease>,
}

impl PreparedRun {
    pub fn spawn(self) -> RunHandle {
        let (start_tx, start_rx) = tokio::sync::oneshot::channel();
        let run = self.spawn_after(start_rx);
        // 接收端被丢 = run 在起跑前就被取消，没人等着开跑
        let _ = start_tx.send(());
        run
    }

    /// 两段式提交：置 Running → 起跑（等令牌）→ 登记 → 放行。
    /// 登记失败则令牌随之丢弃，任务不起跑、不回调，运行位复位——成员表与运行位
    /// 不会留下「有成员没任务」的一半
    pub async fn commit<E>(
        self,
        register: impl FnOnce(&RunHandle) -> Result<(), E>,
    ) -> Result<RunHandle, E> {
        let generation = self.generation;
        let runtime = self.runtime.clone();
        runtime.lock().await.set_state(AgentRunState::Running);
        let (start_tx, start_rx) = tokio::sync::oneshot::channel();
        let run = self.spawn_after(start_rx);
        match register(&run) {
            Ok(()) => {
                let _ = start_tx.send(());
                Ok(run)
            }
            Err(error) => {
                // 令牌被丢 = 任务按「起跑前取消」收尾，循环与回调都不发生
                drop(start_tx);
                let mut rt = runtime.lock().await;
                if rt.run_generation == generation && rt.is_busy() {
                    rt.set_state(AgentRunState::Idle);
                }
                Err(error)
            }
        }
    }

    pub fn spawn_after(self, start: tokio::sync::oneshot::Receiver<()>) -> RunHandle {
        let Self {
            runtime,
            loop_runner,
            scope_id,
            generation,
            cancellation_probe,
            on_done,
            work_lease,
        } = self;
        let (done_tx, done_rx) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            // 只等「可以起跑」这一下。Err 的唯一来源是发送端被丢（commit 的登记
            // 失败）：这一轮没有开始过，不跑循环、不回调，只归位
            if start.await.is_err() {
                let mut rt = runtime.lock().await;
                if rt.run_generation == generation && rt.is_busy() {
                    rt.set_state(AgentRunState::Idle);
                }
                let _ = done_tx.send(true);
                return;
            }
            // 执行任务先接管读租约，再开始 loop。回调也在租约内执行：
            // destroy 必须等子 agent 的待机/失败落库与通知发出后才能删除事实。
            let mut work_lease = work_lease;
            let mut result = loop_runner.run().await.map_err(|error| error.to_string());
            if result.is_ok() && cancellation_probe.is_cancelled() {
                result = Err("Run 已取消".to_string());
            }
            {
                let mut rt = runtime.lock().await;
                // 收尾只在非终态时归位 Idle：循环里已写入的 Error / Settled
                // 是这一轮的真实结局，无条件覆盖等于抹掉（取消与完成共用
                // Settled——是否被取消由 RunEnded 的 outcome 记录，不靠状态
                // 枚举再分一格）。终态由快照/事件面消费，判忙走 is_busy
                if rt.run_generation == generation
                    && !matches!(rt.state, AgentRunState::Error | AgentRunState::Settled)
                {
                    rt.set_state(AgentRunState::Idle);
                }
            }
            if let Some(cb) = &on_done {
                cb(RunCompletion {
                    generation,
                    result: result.clone(),
                })
                .await;
            }
            // 一轮结束后的队列契约：仍排着的条目由新一轮接力投递。循环内的
            // 排干点只覆盖「正常收尾」——中断/出错在到达它之前就退出了，曾
            // 因此让「等本轮结束」的消息永远滞留（实拍「中断后队列里总有一
            // 条消息不发」）。正常收尾时队列已空，这里是空操作；会话关闭时
            // 不动队列（行未销账，重装载会重投）
            {
                let mut rt = runtime.lock().await;
                if !rt.is_busy() && !rt.pending.is_empty() && !rt.scope_cancel.is_cancelled() {
                    // 起轮前置（提档 / 换令牌）与投递空闲分支同一份：
                    // 新的一轮把积压条目当作本轮输入，第一步边界即投递
                    AgentRuntime::begin_turn_locked(&mut rt, None);
                    let prepared = AgentRuntime::prepare_run_locked(
                        &rt,
                        runtime.clone(),
                        scope_id,
                        on_done,
                        work_lease.take(),
                    );
                    prepared.spawn();
                }
            }
            let _ = done_tx.send(true);
        });
        RunHandle { done: done_rx }
    }
}

/// 一轮 Run 的退出结果与代数。代数让迟到的旧轮回调无法覆盖已经接上的
/// 新一轮。
pub struct RunCompletion {
    pub generation: u64,
    pub result: Result<(), String>,
}

/// loop 跑完后的回调（子 agent 用它回待机；主 agent 无）。
/// RunCompletion.result：Ok = 正常完成，Err = 失败或执行被取消。
pub type DoneCallback = Arc<
    dyn Fn(RunCompletion) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>>
        + Send
        + Sync,
>;

/// 执行实体（每个活跃 agent 一个实例）
///
/// 权限差异不靠新标识：工具面走组件集的 surface，不写主历史（记录出口在
/// 组件集的 recorder，只交事实）。
pub struct AgentRuntime {
    /// 会话内唯一身份：主 agent 恒为 "main"，其余由装配方分配
    pub id: String,
    /// 会话里的关联键（None = 会话的主 agent）：路由、日志、审计按它认人，
    /// 也据此判断谁要交回报告
    pub agent_id: Option<String>,
    /// 工作目录（文件夹事实、AGENTS.md 查找、工具的工作根）
    pub working_dir: PathBuf,
    /// 单轮预算（input+output 累计硬上限；None = 不限）
    pub budget_tokens: Option<u64>,
    /// 上下文窗口上限（None = 跟随模型声明的窗口）；每个 Turn 与解析出的模型窗口取小
    pub context_max_tokens: Option<u32>,
    /// 工具白名单：每步与工具箱解析成这一步的工具集
    pub allowed_tools: Vec<String>,
    /// 角色定义的客户端覆盖（None = 用默认身份段）
    pub system_prompt_override: Option<String>,
    /// 会话级上下文策略覆盖（None = 用全局默认）。策略是内核对外的唯一一面，
    /// 模型路由、采样这些产品配置在组件集或业务侧
    pub context_policy: Option<ContextPolicy>,
    /// 上下文策略的全局默认（context_policy 为空时用它）：每步组装请求的生效策略从这里算
    pub(crate) global_policy: ContextPolicy,
    /// 用户上下文（打开的文档 / IDE 集成）：会话经 update_context 改，每步随组装请求
    /// 交给管理器——管理器不保管它
    pub user_context: UserContext,
    /// 子 agent 占用摘要：会话在成员变化时写，每步随组装请求交给管理器（空串 = 不显示）
    pub roster_summary: String,
    /// 上下文管理器（per-agent；trait 对象，锁在实现内部——assemble 含
    /// provider 长 await，组装期间审批/去重等运行时操作不被阻塞）
    pub context_manager: ContextHandle,
    /// 运行状态：只经 [`AgentRuntime::set_state`] 改、经 [`AgentRuntime::state`] 读
    state: AgentRunState,
    /// 当前等待用户处理的交互（审批或提问）：同一时刻只挂一个
    pub pending_interaction: InteractionSlot,
    /// 待投递队列（忙时投递）：一条队列，条目自带投递时机。
    /// 排队与投递各自落账（InputQueued / InputClaimed），崩溃恢复靠重放
    pub pending: VecDeque<PendingMessage>,
    /// 当前轮的取消令牌（每轮 start 时替换；abort 只取消当前轮）
    pub cancel: CancellationToken,
    /// 作用域级生命周期令牌：后台维护任务（后台压缩等）挂它。与 cancel 的
    /// 分工——轮级 abort 不取消维护任务（已发出的请求跑完不浪费），
    /// 业务销毁整个作用域才 cancel
    pub scope_cancel: CancellationToken,
    /// 组件集的共享句柄：每个 Turn 开始拍一张快照，Turn 内稳定；换组件经 Agent 句柄
    pub(crate) components: ComponentHandle,
    /// 请求幂等账：active 那条与最近处理过的若干条
    ledger: RequestLedger,
    /// 执行代数：每次「起一轮执行」加一。迟到的收尾（上一轮的执行结束
    /// 回调）只清自己那代的状态——不加区分会盖掉新一轮刚置的 Running，
    /// busy 门失效、两轮执行并发写同一份消息历史
    pub run_generation: u64,
    /// 当前子 Agent Run 是否已把结果交回主 Agent；新 Run 开始时重置。
    sent_to_main_this_run: bool,
    /// 上一 Turn 的工具名单（有序）：下一 Turn 开始时与它比较出增减，决定要不要通知模型
    last_tool_names: Option<Vec<String>>,
}

impl AgentRuntime {
    /// 出生：所有 agent 共用这一份输入。fork 也是一次出生，只是上下文 / 策略 /
    /// 用户上下文在档案里从被克隆方带来。上下文管理器按组件集的当前快照造
    pub(crate) fn new(profile: AgentProfile, components: ComponentHandle) -> Self {
        let AgentProfile {
            id,
            agent_id,
            working_dir,
            budget_tokens,
            context_max_tokens,
            allowed_tools,
            system_prompt_override,
            context_policy,
            global_policy,
            user_context,
            initial_context,
            scope_cancel,
        } = profile;
        let context_manager = load(&components).context.create(ContextManagerInit {
            initial_context,
            scope_cancel: scope_cancel.clone(),
        });
        // 轮级令牌是作用域令牌的子令牌：销毁作用域取消 scope_cancel 时，
        // 即使关闭竞态里刚好又起了一轮，新 Run 也会立即被同一信号取消。
        // 子令牌仍可被 abort 单独取消，不影响兄弟轮次或后续轮次。
        let cancel = scope_cancel.child_token();
        Self {
            id,
            agent_id,
            working_dir,
            budget_tokens,
            context_max_tokens,
            allowed_tools,
            system_prompt_override,
            context_policy,
            global_policy,
            user_context,
            roster_summary: String::new(),
            context_manager,
            state: AgentRunState::Idle,
            pending_interaction: InteractionSlot::default(),
            pending: VecDeque::new(),
            cancel,
            scope_cancel,
            components,
            ledger: RequestLedger::default(),
            run_generation: 0,
            sent_to_main_this_run: false,
            last_tool_names: None,
        }
    }

    /// 上下文管理器的共享句柄：业务要读这个 agent 此刻的消息账（fork 带走消息）时经它取
    pub fn context_handle(&self) -> ContextHandle {
        self.context_manager.clone()
    }

    /// 本步生效的上下文策略：会话覆盖，没有就用全局默认
    pub fn effective_context_policy(&self) -> ContextPolicy {
        self.context_policy
            .clone()
            .unwrap_or_else(|| self.global_policy.clone())
    }

    /// 会话内共享的权限引擎：子 agent 出生时从主 agent 这里取同一份
    pub fn permission(&self) -> Arc<Mutex<PermissionEngine>> {
        load(&self.components).permission.clone()
    }

    /// 日志、审计与工具上下文里的 agent 名（关联键为空的恒是会话主 agent）
    pub fn agent_name(&self) -> String {
        self.agent_id.clone().unwrap_or_else(|| "main".to_string())
    }

    /// 记下这一 Turn 的工具名单，交回与上一 Turn 相比的（新增, 移除）。
    /// 第一个 Turn 没有上一轮可比，只记不报；没变化也只记
    pub(crate) fn tool_surface_change(
        &mut self,
        names: Vec<String>,
    ) -> Option<(Vec<String>, Vec<String>)> {
        let mut current = names;
        current.sort();
        let previous = self.last_tool_names.replace(current.clone())?;
        let added: Vec<String> = current
            .iter()
            .filter(|name| !previous.contains(name))
            .cloned()
            .collect();
        let removed: Vec<String> = previous
            .iter()
            .filter(|name| !current.contains(name))
            .cloned()
            .collect();
        (!added.is_empty() || !removed.is_empty()).then_some((added, removed))
    }

    /// 准备一轮执行所需数据。准备阶段不修改状态、不创建任务；调用方完成
    /// 成员与持久登记后再同步 spawn，让提交状态和任务存在之间没有取消点。
    pub async fn prepare_run(
        runtime: Arc<Mutex<Self>>,
        scope_id: String,
        on_done: Option<DoneCallback>,
        work_lease: Option<WorkLease>,
    ) -> PreparedRun {
        let rt = runtime.lock().await;
        Self::prepare_run_locked(&rt, runtime.clone(), scope_id, on_done, work_lease)
    }

    fn prepare_run_locked(
        rt: &AgentRuntime,
        runtime: Arc<Mutex<Self>>,
        scope_id: String,
        on_done: Option<DoneCallback>,
        work_lease: Option<WorkLease>,
    ) -> PreparedRun {
        let loop_runner = AgentLoop::new(
            scope_id.clone(),
            rt.components.clone(),
            rt.cancel.clone(),
            rt.context_manager.clone(),
            runtime.clone(),
        );
        PreparedRun {
            runtime,
            loop_runner,
            scope_id,
            generation: rt.run_generation,
            cancellation_probe: rt.cancel.clone(),
            on_done,
            work_lease,
        }
    }

    /// 起一轮的公共前置：把积压条目提前到「并入本轮」、置运行态、记账、
    /// 换新取消令牌。两条起轮路径共用——投递的空闲分支（带着新消息起轮）
    /// 与队列续跑（异常出口后由新一轮接力投递积压条目）。分开写两份必漂移：
    /// 少换令牌这一句，abort 过的会话下一轮起步即退出
    fn begin_turn_locked(rt: &mut Self, request_id: Option<String>) {
        rt.promote_all_to_next_step();
        rt.set_state(AgentRunState::Running);
        rt.run_generation += 1;
        rt.sent_to_main_this_run = false;
        // 幂等对账键（只用户消息有）：忙时入队不碰它，起轮才记
        rt.begin_request(request_id);
        rt.cancel = rt.scope_cancel.child_token();
    }

    pub fn set_state(&mut self, state: AgentRunState) {
        if !transition_is_legal(self.state, state) {
            // 非法迁移不改语义：照原样写入，但要留痕——状态机的调用点全靠人记
            tracing::warn!(
                agent = %self.id,
                from = ?self.state,
                to = ?state,
                "非法的运行状态迁移（按原语义执行）"
            );
        }
        self.state = state;
    }

    pub fn state(&self) -> AgentRunState {
        self.state
    }

    /// 忙闲的唯一判据：会话侧所有「空闲门」（压缩 / 清空 / 回退 / 卸载 /
    /// 休眠扫描 / 投递模式的 FollowUp vs Steer）都必须用它，不允许各自
    /// 比较 state 枚举——终态保护后主 agent 完成停在 Settled，按
    /// state == Idle 判空闲的门会永久拒绝（/compact /clear /rewind /unload
    /// 对跑过的会话会全部失效）
    pub fn is_busy(&self) -> bool {
        matches!(
            self.state,
            AgentRunState::Running | AgentRunState::WaitingForUser
        )
    }

    /// 可以动手收走它了：没有在跑的轮次、没有排队输入、没有在等用户。
    /// 会话的休眠扫描与冷卸载门都读这一处——两处各写一遍这三个条件，
    /// 日后加一个「待办」来源就会一边漏
    pub fn is_quiescent(&self) -> bool {
        !self.is_busy() && self.pending.is_empty() && !self.pending_interaction.is_pending()
    }

    pub fn mark_sent_to_main(&mut self) {
        self.sent_to_main_this_run = true;
    }

    pub fn sent_to_main_this_run(&self) -> bool {
        self.sent_to_main_this_run
    }

    /// 唯一入口：收下一条待投递的消息。先入队，再看自身状态——
    /// 空闲就把它（连同队列积压）随新一轮带上；忙就挂着，等投递边界。
    ///
    /// 判忙闲在这里、不在调用方：调用方（会话）只管校验与路由。
    /// 入队与投递各自落账（InputQueued / InputClaimed），崩溃恢复靠重放。
    ///
    /// 幂等（只用户消息带 request_id）也在这里判：判定与入队必须同在一把锁
    /// 内。调用方若先在外面查一遍「这个 request_id 处理过没有」、再进来入队，
    /// 两步之间能插进另一条同 request_id 的投递——两边都通过检查，同一条用户
    /// 消息入队两遍（上下文里两份，收尾后还能再起一轮）。
    pub async fn deliver(
        runtime: &Arc<Mutex<Self>>,
        scope_id: &str,
        delivery: Delivery,
    ) -> Result<Delivered, String> {
        let Delivery {
            input,
            request_id,
            on_done,
            run_lease,
            wake,
        } = delivery;
        let id = uuid::Uuid::new_v4().simple().to_string();
        // 推送挂起的输入时广播的正文：没有文本块（纯附件）时为空
        let text = input.message.text_content().unwrap_or_default().to_string();
        let (start, position) = {
            let mut rt = runtime.lock().await;
            // 读当前快照：入队账与事件出口跟之后的运行用同一份组件集
            let components = load(&rt.components);
            // 幂等：同一 request_id 只要还在这台 runtime 的账上（正在跑 / 已
            // 处理完）就到此为止，不再入队
            if let Some(request_id) = request_id.as_deref() {
                if rt.is_request_processed(request_id) {
                    return Ok(Delivered::AlreadyProcessed);
                }
                if rt.active_request_id() == Some(request_id) {
                    return Ok(Delivered::InFlight);
                }
            }
            // 入队账在幂等锁内写：判定与落账原子，重投不会双份
            components
                .recorder
                .enqueued(&id, &input)
                .map_err(|error| error.to_string())?;
            let crate::agent::inbox::QueuedInput {
                message,
                priority,
                timing: mode,
                origin: source,
            } = input;
            let position = rt.enqueue(mode, id.clone(), message.clone(), priority, source.clone());
            // 广播放在同一把锁内：入队事件必须先于后续 claim 事件到达
            // （起轮分支的 claim 发生在 spawn 的任务里，仍在此之后）
            components
                .sink
                .emit(AgentUpdate::InputQueued {
                    id,
                    text,
                    origin: source,
                    delivery: mode,
                })
                .await;
            let start = if !rt.is_busy() && wake {
                // 空闲：队列里积压的条目比这条更早，一起提前到本轮
                // 幂等对账键（只用户消息有）：忙时入队不碰它，
                // 起轮才记——「正在处理的请求」是轮一级的事实
                Self::begin_turn_locked(&mut rt, request_id);
                let prepared = Self::prepare_run_locked(
                    &rt,
                    runtime.clone(),
                    scope_id.to_string(),
                    on_done,
                    run_lease,
                );
                Some(prepared.spawn())
            } else {
                None
            };
            (start, position)
        };

        match start {
            Some(run) => Ok(Delivered::Started(run)),
            None => Ok(Delivered::Queued(position)),
        }
    }

    /// 收下一条待投递的消息：入队，返回排队位次（1-based；「已排队：第 N 位」提示用）
    pub fn enqueue(
        &mut self,
        timing: DeliveryTiming,
        id: String,
        message: crate::agent::message::AgentMessage,
        priority: u8,
        origin: crate::agent::inbox::InputOrigin,
    ) -> usize {
        // 按来源优先级插入，同级保序（FIFO）。用户输入不会被机器事件
        // 甩到后面，也不必等它们先清空——同一边界内只是先后顺序
        let at = self
            .pending
            .iter()
            .position(|p| p.input.priority > priority)
            .unwrap_or(self.pending.len());
        self.pending.insert(
            at,
            PendingMessage {
                id,
                input: crate::agent::inbox::QueuedInput {
                    message,
                    priority,
                    timing,
                    origin,
                },
            },
        );
        at + 1
    }

    pub fn dequeue(&mut self, id: &str) -> Option<PendingMessage> {
        let pos = self.pending.iter().position(|x| x.id == id)?;
        self.pending.remove(pos)
    }

    /// 取走「并入当前轮」的条目（step 边界；其余保持原序留在队列）
    pub fn claim_next_step(&mut self) -> Vec<PendingMessage> {
        self.claim_if(|t| t == DeliveryTiming::NextStep)
    }

    /// 取走全部待投递条目（本轮终止判定用；非空则不结算、续跑）。
    /// 两个档位一起取：模型已给出最终回答时，「并入当前轮」的条目若没赶上
    /// 最后一个 step 边界，同样代表用户要接着说——不兜底就会滞留到下次发送
    pub fn drain_pending(&mut self) -> Vec<PendingMessage> {
        self.pending.drain(..).collect()
    }

    /// 按档位取件：命中的按序取走，其余保持原序留下
    fn claim_if(&mut self, take: impl Fn(DeliveryTiming) -> bool) -> Vec<PendingMessage> {
        let mut taken = Vec::new();
        let mut rest = VecDeque::new();
        for item in self.pending.drain(..) {
            if take(item.input.timing) {
                taken.push(item)
            } else {
                rest.push_back(item)
            }
        }
        self.pending = rest;
        taken
    }

    /// 空闲起新轮前调用：把队列里积压的条目全部提前到「下一个 step 边界」——
    /// 它们比刚进来的这条更早，随本轮一起被消费（abort 保留的条目据此
    /// 在下次显式 send 时按序生效）
    pub fn promote_all_to_next_step(&mut self) {
        for item in self.pending.iter_mut() {
            item.input.timing = DeliveryTiming::NextStep;
        }
    }

    pub fn begin_request(&mut self, request_id: Option<String>) {
        self.ledger.begin(request_id);
    }
    pub fn active_request_id(&self) -> Option<&str> {
        self.ledger.active()
    }

    pub fn is_request_processed(&self, request_id: &str) -> bool {
        self.ledger.has_display_entry(request_id)
    }

    pub fn finish_request(&mut self) {
        self.ledger.finish();
    }
}

// ─── 待投递队列 ───

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::message::AgentMessage;
    use crate::agent::runtime::component_set::ComponentSet;

    /// commit 的登记失败：令牌被丢、任务不起跑（循环不会把状态推到 Error），
    /// 运行位复位，错误原样交回
    #[tokio::test]
    async fn a_failed_commit_leaves_the_run_unstarted_and_the_slot_idle() {
        let runtime = Arc::new(Mutex::new(test_runtime()));
        let prepared =
            AgentRuntime::prepare_run(runtime.clone(), "scope".to_string(), None, None).await;
        let refused = prepared
            .commit(|_| Err::<(), _>("成员表登记失败".to_string()))
            .await;
        assert!(refused.is_err(), "登记失败必须原样交回，不能假装起跑了");
        assert!(!runtime.lock().await.is_busy(), "运行位已复位");

        // 给后台任务跑到 start.await 的机会：它必须按「起跑前取消」收尾。
        // 真跑起来的话空选择器会让这一轮落到 Error
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(
            runtime.lock().await.state(),
            AgentRunState::Idle,
            "任务没有起跑，运行位仍是 Idle"
        );
    }

    /// 最小 runtime：组件集全用空实现。取件只读 self.pending、不碰组件，
    /// 所以不必真起 provider / 工具安装 / 执行服务
    fn test_runtime() -> AgentRuntime {
        crate::tests::test_runtime(
            ComponentSet::new(
                Arc::new(crate::tests::TestSelector::empty()),
                Arc::new(crate::tests::TestContextFactory),
                Arc::new(crate::tests::TestPrompt::default()),
            ),
            &std::env::temp_dir(),
        )
    }

    fn push(rt: &mut AgentRuntime, id: &str, timing: DeliveryTiming) {
        rt.enqueue(
            timing,
            id.to_string(),
            AgentMessage::user(id),
            1,
            crate::agent::inbox::InputOrigin {
                kind: "user".into(),
                id: None,
                display_name: None,
            },
        );
    }

    fn ids(items: &[PendingMessage]) -> Vec<&str> {
        items.iter().map(|item| item.id.as_str()).collect()
    }

    /// step 边界只取「并入当前轮」的：命中按入队序取走，「等本轮结束」原序留着
    #[test]
    fn claim_next_step_takes_steer_entries_in_order_and_leaves_follow_ups() {
        let mut rt = test_runtime();
        push(&mut rt, "a", DeliveryTiming::NextTurn);
        push(&mut rt, "b", DeliveryTiming::NextStep);
        push(&mut rt, "c", DeliveryTiming::NextTurn);
        push(&mut rt, "d", DeliveryTiming::NextStep);

        let claimed = rt.claim_next_step();
        assert_eq!(ids(&claimed), vec!["b", "d"], "steer 按入队序取走");
        assert_eq!(
            claimed[0].input.message.text_content(),
            Some("b"),
            "取走的是完整消息"
        );

        let left = rt
            .pending
            .iter()
            .map(|item| (item.id.as_str(), item.input.timing))
            .collect::<Vec<_>>();
        assert_eq!(
            left,
            vec![
                ("a", DeliveryTiming::NextTurn),
                ("c", DeliveryTiming::NextTurn)
            ],
            "followUp 原序留下且档位不变"
        );

        // 只剩「等本轮结束」时 step 边界无事可做：空取也不许动队列
        assert!(rt.claim_next_step().is_empty(), "没有 steer 就不取");
        assert_eq!(rt.pending.len(), 2, "空取不动队列");
    }

    /// 终止判定两档一起取：收尾窗口里没赶上 step 边界的 steer 也要一起带走
    #[test]
    fn drain_pending_takes_both_tiers_in_order_then_empties() {
        let mut rt = test_runtime();
        push(&mut rt, "a", DeliveryTiming::NextStep);
        push(&mut rt, "b", DeliveryTiming::NextTurn);
        push(&mut rt, "c", DeliveryTiming::NextStep);

        let drained = rt.drain_pending();
        assert_eq!(
            ids(&drained),
            vec!["a", "b", "c"],
            "两档混排按入队序一次取尽"
        );
        assert!(rt.pending.is_empty(), "取完队列清空");
        assert!(rt.drain_pending().is_empty(), "再取为空");
    }
    /// 队列按来源优先级插入、同级保序：任务完成与定时唤醒排在用户输入之前
    ///（它们是模型正在等的答案），同类之间保持先来先到
    #[test]
    fn enqueue_orders_by_source_priority() {
        fn put(rt: &mut AgentRuntime, id: &str, priority: u8, kind: &str) {
            rt.enqueue(
                DeliveryTiming::NextStep,
                id.to_string(),
                AgentMessage::user(id),
                priority,
                crate::agent::inbox::InputOrigin {
                    kind: kind.into(),
                    id: None,
                    display_name: None,
                },
            );
        }
        let mut rt = test_runtime();
        put(&mut rt, "user-1", 1, "user");
        put(&mut rt, "task-1", 0, "task");
        put(&mut rt, "user-2", 1, "user");
        put(&mut rt, "timer-1", 0, "timer");

        let order: Vec<String> = rt.claim_next_step().into_iter().map(|p| p.id).collect();
        assert_eq!(
            order,
            vec!["task-1", "timer-1", "user-1", "user-2"],
            "机器事件在前（同类保序），用户输入在后（同类保序）"
        );
    }

    /// 幂等判定与入队在同一把锁里：同一 request_id 正在跑 / 已跑完，都不再入队。
    /// 忙态由测试直接置上——真起一轮要 provider 与工具执行，这里只验判定本身
    #[tokio::test]
    async fn deliver_dedups_the_same_request_id_in_the_enqueue_critical_section() {
        let delivery = |text: &str, request_id: Option<&str>| Delivery {
            input: crate::tests::test_queued(AgentMessage::user(text), 1, "user"),
            request_id: request_id.map(str::to_string),
            on_done: None,
            run_lease: None,
            wake: true,
        };
        let runtime = Arc::new(Mutex::new(test_runtime()));
        {
            let mut rt = runtime.lock().await;
            // 忙：deliver 只入队、不起轮，测试不必准备 provider
            rt.set_state(AgentRunState::Running);
            rt.begin_request(Some("req-1".to_string()));
        }

        let in_flight =
            AgentRuntime::deliver(&runtime, "test-session", delivery("dup", Some("req-1")))
                .await
                .expect("重复投递不算传输错误");
        assert!(
            matches!(in_flight, Delivered::InFlight),
            "同一 request_id 正在跑：拒绝再入队"
        );

        {
            let mut rt = runtime.lock().await;
            rt.finish_request();
            rt.set_state(AgentRunState::Running);
        }
        let processed =
            AgentRuntime::deliver(&runtime, "test-session", delivery("dup", Some("req-1")))
                .await
                .expect("重复投递不算传输错误");
        assert!(
            matches!(processed, Delivered::AlreadyProcessed),
            "同一 request_id 已处理完：拒绝再入队"
        );
        assert!(
            runtime.lock().await.pending.is_empty(),
            "两次重复投递都不许进队列（否则上下文里会有两份）"
        );

        // 别的 request_id 不受影响：正常入队（幂等只认自己的键，不封整个队列）
        let other =
            AgentRuntime::deliver(&runtime, "test-session", delivery("next", Some("req-2")))
                .await
                .expect("不同 request_id 正常入队");
        assert!(matches!(other, Delivered::Queued(1)), "忙时入队，位次 1");
        assert_eq!(
            runtime.lock().await.pending.len(),
            1,
            "只有这条新消息在队列里"
        );
    }

    /// 迁移表：表内放行；表外的组合仍按原语义执行（只日志告警，不改行为）
    #[tokio::test]
    async fn illegal_transitions_are_logged_but_do_not_change_behaviour() {
        use AgentRunState::{Error, Idle, Running, Settled, WaitingForUser};

        // 合法：一条正常的轮次会走这些边
        for (from, to) in [
            (Idle, Running),
            (Running, WaitingForUser),
            (WaitingForUser, Running),
            (Running, Settled),
            (Settled, Running),
            (Running, Error),
            (Error, Idle),
        ] {
            assert!(transition_is_legal(from, to), "{from:?} → {to:?} 应合法");
        }
        // 非法：跳级或倒退，都不在表里
        assert!(!transition_is_legal(Idle, Settled));
        assert!(!transition_is_legal(Idle, WaitingForUser));
        assert!(!transition_is_legal(Settled, WaitingForUser));

        // 语义不变：非法迁移照写入，只是留痕
        let mut rt = test_runtime();
        rt.set_state(Idle);
        rt.set_state(Settled);
        assert_eq!(rt.state(), Settled, "非法迁移也按原语义执行");
    }
}
