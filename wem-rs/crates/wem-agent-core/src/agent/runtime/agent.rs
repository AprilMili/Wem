//! AgentRuntime — 执行实体（「agent」在代码里的对应物）
//!
//! 每个活跃 agent 一个实例：身份（id）、出生档案里不算组件的数（工作目录、预算、
//! 允许与拒绝两份工具名单、身份段覆盖）、运行状态（state/pending_interaction/cancel）都住这里；
//! 差异只在出生时填不同字段，执行（run）完全复用。
//!
//! 组件经 ComponentSet 注入（模型路由 / 上下文工厂 / 文案 / 工具箱 / 执行资源 / 钩子 /
//! 统计 / 事件流 / 记录器），运行时持它的共享句柄：每个 Turn 开始拍一张快照，Turn 内
//! 稳定，Turn 间可换（换的规则在 Agent 句柄上）。crate 外只经 Agent::assemble 出生。
//!
//! 数据侧的消息记录在上层（历史可重放重建）；作用域键随出生档案进来，内核不
//! 解释——工具上下文、钩子载荷与收尾接力起的新一轮都按它寻址，产品给会话 id，
//! 独立使用给 standalone。user_context 归运行时，每步随组装请求交给管理器
//!（管理器不保管它）。成员组织（谁跟谁同一个作用域）归上层——AgentRuntime 是
//! 纯执行实体，不管组织。

use std::path::PathBuf;
use std::sync::Arc;

use super::component_set::{ComponentHandle, load};
use super::interaction_slot::InteractionSlot;
use super::profile::AgentProfile;
use super::runtime_error::AgentError;

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::agent::events::AgentUpdate;
use crate::agent::events::LoopPhase;
use crate::agent::inbox::{Inbox, PendingMessage};
use crate::agent::permission::PermissionEngine;
use crate::agent::runtime::loop_runner::AgentLoop;
use crate::agent::runtime::run_ended::RunOutcome;
use crate::agent::runtime::run_settlement::settle_run;

use super::{ContextHandle, ContextManagerInit, ContextShared, UserContext};
use crate::agent::tools::question::{Question, QuestionReply};
use crate::model::ToolDef;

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

/// 一次投递请求：要投的消息 + 它的投递参数
pub struct Delivery {
    /// 排队区的条目形状：业务把来源翻好（优先级 / 时机 / 来源事实）再交进来
    pub input: crate::agent::inbox::QueuedInput,
    /// 用户请求的幂等键（仅用户消息带；起轮时记账用）
    pub request_id: Option<String>,
    /// 本次投递若真正起 Run，则由执行任务接管的会话读租约。忙时只入队，
    /// 租约在函数返回时释放；空闲起轮时移动到后台任务，直到 loop 结束才释放。
    /// 这样 destroy 的写租约等待的是执行本身。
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

/// 已启动的一轮执行。可被多个等待方同时等待。
#[derive(Debug, Clone)]
pub struct RunHandle {
    done: tokio::sync::watch::Receiver<bool>,
}

impl RunHandle {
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
    generation: u64,
    work_lease: Option<WorkLease>,
    /// 这一轮的取消令牌：监督者据它决定协作等待还是强制中止
    cancel: CancellationToken,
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
    /// 登记失败则令牌随之丢弃，任务不起跑，运行位复位——成员表与运行位
    /// 不会留下「有成员没任务」的一半
    pub async fn commit<E>(self, register: impl FnOnce() -> Result<(), E>) -> Result<RunHandle, E> {
        let generation = self.generation;
        let runtime = self.runtime.clone();
        runtime.lock().await.set_state(AgentRunState::Running);
        let (start_tx, start_rx) = tokio::sync::oneshot::channel();
        let run = self.spawn_after(start_rx);
        match register() {
            Ok(()) => {
                let _ = start_tx.send(());
                Ok(run)
            }
            Err(error) => {
                // 令牌被丢 = 任务按「起跑前取消」收尾，循环不会发生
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
            generation,
            work_lease,
            cancel,
        } = self;
        let (done_tx, done_rx) = tokio::sync::watch::channel(false);
        tokio::spawn(async move {
            // 只等「可以起跑」这一下。Err 的唯一来源是发送端被丢（commit 的登记
            // 失败）：这一轮没有开始过，不跑循环；运行位由丢令牌的 commit 归位
            if start.await.is_err() {
                let _ = done_tx.send(true);
                return;
            }
            // 监督者：循环在自己的任务里跑；取消请求先给一个期限让协作路径收尾
            //（保住已生成的文字、补齐配对、落记录），到期没回来的等待就是不看
            // 令牌的那种（建流、退避、同步摘要），中止任务。结局一律交给收尾函数
            // biased：已经跑完的一轮不再广播 Cancelling——取消晚到不等于取消
            let components = load(&runtime.lock().await.components);
            let mut task = tokio::spawn(async move { loop_runner.run().await });
            let joined = tokio::select! {
                biased;
                joined = &mut task => joined,
                _ = cancel.cancelled() => {
                    components.sink.send(AgentUpdate::PhaseChanged {
                        phase: LoopPhase::Cancelling,
                    });
                    tokio::select! {
                        joined = &mut task => joined,
                        _ = tokio::time::sleep(CANCEL_GRACE) => {
                            task.abort();
                            let _ = task.await;
                            Ok(Ok(RunOutcome::Cancelled))
                        }
                    }
                }
            };
            let end = match joined {
                Ok(result) => result,
                // run() 已把循环里的 panic 转成普通错误；走到这里的 panic 只能来自外壳
                Err(join) if join.is_panic() => Err(AgentError::Internal("执行任务 panic".into())),
                Err(_) => Ok(RunOutcome::Cancelled),
            };
            settle_run(&runtime, generation, &components, work_lease, end).await;
            let _ = done_tx.send(true);
        });
        RunHandle { done: done_rx }
    }
}

/// 取消的期限：令牌触发后给协作退出这么多时间——读流时退出能保住已生成的
/// 文字、给点名的工具补配对、落终态记录，这些都在本地几步之内；到期没回来的
/// 是不看令牌的等待（建流、退避、同步摘要），只能中止。再长用户就会觉得没反应
pub(crate) const CANCEL_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// 执行实体（每个活跃 agent 一个实例）
///
/// 工具范围不靠新标识：出生档案里的允许与拒绝名单说话，不写主历史（记录出口在
/// 组件集的 recorder，只交事实）。
pub struct AgentRuntime {
    /// 会话内唯一身份（装配方分配；日志、审计与工具上下文按它认人）
    pub id: String,
    /// 会话里的关联键（None = 会话的主 agent）：路由、日志、审计按它认人
    pub agent_id: Option<String>,
    /// 出生档案里的作用域键：这一轮的工具上下文、钩子载荷与收尾接力都按它寻址
    pub scope_id: String,
    /// 工作目录（文件夹事实、AGENTS.md 查找、工具的工作根）
    pub working_dir: PathBuf,
    /// 单轮预算（input+output 累计硬上限；None = 不限）
    pub budget_tokens: Option<u64>,
    /// 上下文窗口上限（None = 跟随模型声明的窗口）；每个 Turn 与解析出的模型窗口取小
    pub context_max_tokens: Option<u32>,
    /// 出生名单：None = 全部，Some = 只给这些。每步与工具箱解析成这一步的工具集
    pub allowed_tools: Option<Vec<String>>,
    /// 拒绝名单：允许名单之内的也拿不到（主 agent 用它排除回传通道）
    pub denied_tools: Vec<String>,
    /// 角色定义的客户端覆盖（None = 用默认身份段）
    pub system_prompt_override: Option<String>,
    /// Tool schema 的软预算（出生档案里的那一个）：每步解析工具表按它裁可选来源，
    /// 算好的表带着它交出去，组装请求不再另送一遍。压缩配置不在这里——它是上下文
    /// 管理器自己的，经口推
    pub tool_schema_budget_tokens: u32,
    /// 用户上下文（打开的文档 / IDE 集成）：经 set_user_context 改，每步随组装请求
    /// 交给管理器——管理器不保管它
    pub user_context: UserContext,
    /// 子 agent 占用摘要：会话在成员变化时写，每步随组装请求交给管理器（空串 = 不显示）
    pub roster_summary: String,
    /// 上下文代数：每次 Step 组装、以及 step 之外的每次上下文变化（换模型、手动
    /// 压缩、清空、回退）加一。ContextChanged 事件带它，订阅方据此丢弃迟到的旧报告
    pub context_generation: u64,
    /// 上一步报告里的警告：只在变化时才广播（压不动一旦出现就每步都在报告里，
    /// 重复广播等于刷屏）
    last_context_warnings: Vec<String>,
    /// 上下文管理器（per-agent；trait 对象，锁在实现内部——assemble 含
    /// provider 长 await，组装期间审批/去重等运行时操作不被阻塞）
    pub context_manager: ContextHandle,
    /// 运行状态：只经 [`AgentRuntime::set_state`] 改、经 [`AgentRuntime::state`] 读
    state: AgentRunState,
    /// 当前等待用户处理的交互（审批或提问）：同一时刻只挂一个
    pub pending_interaction: InteractionSlot,
    /// 收件箱：排队区 + 请求幂等账（排队、出队、对账都在它那里）
    pub inbox: Inbox,
    /// 当前轮的取消令牌（每轮 start 时替换；abort 只取消当前轮）
    pub cancel: CancellationToken,
    /// 作用域级生命周期令牌：后台维护任务（后台压缩等）挂它。与 cancel 的
    /// 分工——轮级 abort 不取消维护任务（已发出的请求跑完不浪费），
    /// 业务销毁整个作用域才 cancel
    pub scope_cancel: CancellationToken,
    /// 组件集的共享句柄：每个 Turn 开始拍一张快照，Turn 内稳定；换组件经 Agent 句柄
    pub(crate) components: ComponentHandle,
    /// 执行代数：每次「起一轮执行」加一。迟到的收尾（上一轮的执行结束
    /// 回调）只清自己那代的状态——不加区分会盖掉新一轮刚置的 Running，
    /// busy 门失效、两轮执行并发写同一份消息历史
    pub run_generation: u64,
    /// 上一 Turn 的工具表（含名字、描述、schema 与顺序）：下一 Turn 开始时整表
    /// 比较，决定要不要通知模型
    last_tool_defs: Option<Vec<ToolDef>>,
}

impl AgentRuntime {
    /// 出生：所有 agent 共用这一份输入。fork 也是一次出生，只是上下文 / 用户上下文
    /// 在档案里从被克隆方带来。上下文管理器按组件集的当前快照造，记录器也从
    /// 那份快照里取——与循环写消息记录的是同一个实例
    pub(crate) fn new(profile: AgentProfile, components: ComponentHandle) -> Self {
        let AgentProfile {
            id,
            agent_id,
            scope_id,
            working_dir,
            budget_tokens,
            context_max_tokens,
            allowed_tools,
            denied_tools,
            system_prompt_override,
            tool_schema_budget_tokens,
            user_context,
            initial_context,
            scope_cancel,
        } = profile;
        let snapshot = load(&components);
        let context_manager = snapshot.context.create(
            ContextManagerInit {
                initial_context,
                scope_cancel: scope_cancel.clone(),
            },
            ContextShared {
                recorder: snapshot.recorder.clone(),
            },
        );
        // 轮级令牌是作用域令牌的子令牌：销毁作用域取消 scope_cancel 时，
        // 即使关闭竞态里刚好又起了一轮，新 Run 也会立即被同一信号取消。
        // 子令牌仍可被 abort 单独取消，不影响兄弟轮次或后续轮次。
        let cancel = scope_cancel.child_token();
        Self {
            id,
            agent_id,
            scope_id,
            working_dir,
            budget_tokens,
            context_max_tokens,
            allowed_tools,
            denied_tools,
            system_prompt_override,
            tool_schema_budget_tokens,
            user_context,
            roster_summary: String::new(),
            context_generation: 0,
            last_context_warnings: Vec::new(),
            context_manager,
            state: AgentRunState::Idle,
            pending_interaction: InteractionSlot::default(),
            inbox: Inbox::default(),
            cancel,
            scope_cancel,
            components,

            run_generation: 0,
            last_tool_defs: None,
        }
    }

    /// 上下文管理器的共享句柄：业务要读这个 agent 此刻的消息账（fork 带走消息）时经它取
    pub fn context_handle(&self) -> ContextHandle {
        self.context_manager.clone()
    }

    /// 用户上下文整份换掉：下一个 Step 的组装请求就带上新的
    pub fn set_user_context(&mut self, ctx: UserContext) {
        self.user_context = ctx;
    }

    /// 模型换了：按当前路由解析一次新额度推进上下文管理器，再广播一条
    /// ContextChanged——已用不变、分母跟着新窗口走。空闲时没有别的事件，界面的
    /// ctx% 否则要等下一轮才换分母。路由不上就没有新额度可报：不广播，原因由
    /// 下一轮开头那条失败给出。调用方持有运行时锁
    pub async fn announce_context_budget(&mut self) {
        let components = load(&self.components);
        // 主 agent 没有 id（只是关联键）：空串就是「主」
        let Ok(resolved) = components.resolve_model(
            &self.agent_id.clone().unwrap_or_default(),
            self.context_max_tokens,
        ) else {
            return;
        };
        self.context_manager
            .set_budget(resolved.context_budget_tokens)
            .await;
        self.announce_context_changed();
    }

    /// 上下文在 step 之外变了（换模型改了额度、手动压缩、清空、回退）：推进代数并
    /// 广播一条 ContextChanged。只发信号不带数字：占用由订阅方经 ContextManager::report
    /// 查。调用方持有运行时锁
    pub fn announce_context_changed(&mut self) {
        self.context_generation += 1;
        load(&self.components)
            .sink
            .send(AgentUpdate::ContextChanged {
                generation: self.context_generation,
            });
    }

    /// 会话内共享的权限引擎：子 agent 出生时从主 agent 这里取同一份
    pub fn permission(&self) -> Arc<Mutex<PermissionEngine>> {
        load(&self.components).permission.clone()
    }

    /// 日志、审计与工具上下文里的 agent 名：出生时装配方给的身份名
    pub fn agent_name(&self) -> String {
        self.id.clone()
    }

    /// 记下这一 Turn 的工具表，交回与上一 Turn 相比的（新增, 移除）完整定义。
    /// 同名改定义记为移除旧定义 + 新增新定义；第一个 Turn 只记不报；没变化只记
    pub(crate) fn tool_set_change(
        &mut self,
        current: Vec<ToolDef>,
    ) -> Option<(Vec<ToolDef>, Vec<ToolDef>)> {
        let previous = self.last_tool_defs.replace(current.clone())?;
        if previous == current {
            return None;
        }
        let added: Vec<ToolDef> = current
            .iter()
            .filter(|def| !previous.contains(*def))
            .cloned()
            .collect();
        let removed: Vec<ToolDef> = previous
            .iter()
            .filter(|def| !current.contains(*def))
            .cloned()
            .collect();
        if added.is_empty() && removed.is_empty() {
            // 定义与名字集合都没变，只剩顺序变化：整表换一遍来表达这次变化
            return Some((current, previous));
        }
        Some((added, removed))
    }

    /// 记下这一步报告里的警告，交回要广播的那几条：上一步已经报过的不再报
    pub(crate) fn context_warnings_to_announce(&mut self, warnings: &[String]) -> Vec<String> {
        let fresh: Vec<String> = warnings
            .iter()
            .filter(|warning| !self.last_context_warnings.contains(warning))
            .cloned()
            .collect();
        self.last_context_warnings = warnings.to_vec();
        fresh
    }

    /// 准备一轮执行所需数据。准备阶段不修改状态、不创建任务；调用方完成
    /// 成员与持久登记后再同步 spawn，让提交状态和任务存在之间没有取消点。
    /// 作用域键从运行时取：投递起轮与收尾接力两条路都经这里，不会一个带会话 id、
    /// 一个带别的
    pub async fn prepare_run(
        runtime: Arc<Mutex<Self>>,
        work_lease: Option<WorkLease>,
    ) -> PreparedRun {
        let rt = runtime.lock().await;
        Self::prepare_run_locked(&rt, runtime.clone(), work_lease)
    }

    pub(super) fn prepare_run_locked(
        rt: &AgentRuntime,
        runtime: Arc<Mutex<Self>>,
        work_lease: Option<WorkLease>,
    ) -> PreparedRun {
        let loop_runner = AgentLoop::new(
            rt.scope_id.clone(),
            rt.components.clone(),
            rt.cancel.clone(),
            rt.context_manager.clone(),
            runtime.clone(),
        );
        PreparedRun {
            runtime,
            loop_runner,
            generation: rt.run_generation,
            work_lease,
            cancel: rt.cancel.clone(),
        }
    }

    /// 起一轮的公共前置：把积压条目提前到「并入本轮」、置运行态、记账、
    /// 换新取消令牌。两条起轮路径共用——投递的空闲分支（带着新消息起轮）
    /// 与队列续跑（异常出口后由新一轮接力投递积压条目）。分开写两份必漂移：
    /// 少换令牌这一句，abort 过的会话下一轮起步即退出
    pub(super) fn begin_turn_locked(rt: &mut Self, request_id: Option<String>) {
        rt.inbox.promote_all_to_next_step();
        rt.set_state(AgentRunState::Running);
        rt.run_generation += 1;
        // 幂等对账键（只用户消息有）：忙时入队不碰它，起轮才记
        rt.inbox.begin_request(request_id);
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
        !self.is_busy() && self.inbox.is_empty() && !self.pending_interaction.is_pending()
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
        delivery: Delivery,
    ) -> Result<Delivered, String> {
        let Delivery {
            input,
            request_id,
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
                if rt.inbox.is_request_processed(request_id) {
                    return Ok(Delivered::AlreadyProcessed);
                }
                if rt.inbox.active_request_id() == Some(request_id) {
                    return Ok(Delivered::InFlight);
                }
            }
            // 入队账在幂等锁内写：判定与落账原子，重投不会双份
            components
                .recorder
                .enqueued(&id, &input)
                .map_err(|error| error.to_string())?;
            let mode = input.timing;
            let source = input.origin.clone();
            let position = rt.inbox.enqueue(PendingMessage {
                id: id.clone(),
                input,
            });
            // 广播放在同一把锁内：入队事件必须先于后续 claim 事件到达
            // （起轮分支的 claim 发生在 spawn 的任务里，仍在此之后）
            components.sink.send(AgentUpdate::InputQueued {
                id,
                text,
                origin: source,
                delivery: mode,
            });
            let start = if !rt.is_busy() && wake {
                // 空闲：队列里积压的条目比这条更早，一起提前到本轮
                // 幂等对账键（只用户消息有）：忙时入队不碰它，
                // 起轮才记——「正在处理的请求」是轮一级的事实
                Self::begin_turn_locked(&mut rt, request_id);
                let prepared = Self::prepare_run_locked(&rt, runtime.clone(), run_lease);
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
}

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
        let prepared = AgentRuntime::prepare_run(runtime.clone(), None).await;
        let refused = prepared
            .commit(|| Err::<(), _>("成员表登记失败".to_string()))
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

    /// 幂等判定与入队在同一把锁里：同一 request_id 正在跑 / 已跑完，都不再入队。
    /// 忙态由测试直接置上——真起一轮要 provider 与工具执行，这里只验判定本身
    #[tokio::test]
    async fn deliver_dedups_the_same_request_id_in_the_enqueue_critical_section() {
        let delivery = |text: &str, request_id: Option<&str>| Delivery {
            input: crate::tests::test_queued(AgentMessage::user(text), 1, "user"),
            request_id: request_id.map(str::to_string),
            run_lease: None,
            wake: true,
        };
        let runtime = Arc::new(Mutex::new(test_runtime()));
        {
            let mut rt = runtime.lock().await;
            // 忙：deliver 只入队、不起轮，测试不必准备 provider
            rt.set_state(AgentRunState::Running);
            rt.inbox.begin_request(Some("req-1".to_string()));
        }

        let in_flight = AgentRuntime::deliver(&runtime, delivery("dup", Some("req-1")))
            .await
            .expect("重复投递不算传输错误");
        assert!(
            matches!(in_flight, Delivered::InFlight),
            "同一 request_id 正在跑：拒绝再入队"
        );

        {
            let mut rt = runtime.lock().await;
            rt.inbox.finish_request();
            rt.set_state(AgentRunState::Running);
        }
        let processed = AgentRuntime::deliver(&runtime, delivery("dup", Some("req-1")))
            .await
            .expect("重复投递不算传输错误");
        assert!(
            matches!(processed, Delivered::AlreadyProcessed),
            "同一 request_id 已处理完：拒绝再入队"
        );
        assert!(
            runtime.lock().await.inbox.is_empty(),
            "两次重复投递都不许进队列（否则上下文里会有两份）"
        );

        // 别的 request_id 不受影响：正常入队（幂等只认自己的键，不封整个队列）
        let other = AgentRuntime::deliver(&runtime, delivery("next", Some("req-2")))
            .await
            .expect("不同 request_id 正常入队");
        assert!(matches!(other, Delivered::Queued(1)), "忙时入队，位次 1");
        assert_eq!(
            runtime.lock().await.inbox.len(),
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

    fn def(name: &str, description: &str, schema: serde_json::Value) -> ToolDef {
        ToolDef {
            name: name.into(),
            description: description.into(),
            input_schema: schema,
        }
    }

    /// 整表比较：名字、描述、schema、顺序任一变化都报；同名改定义 = removed 旧 + added 新
    #[test]
    fn tool_set_change_compares_the_whole_table() {
        let mut rt = test_runtime();
        let a = def("a", "旧说明", serde_json::json!({ "type": "object" }));
        let b = def("b", "b", serde_json::json!({ "type": "object" }));
        assert!(
            rt.tool_set_change(vec![a.clone(), b.clone()]).is_none(),
            "第一个 Turn 只记不报"
        );
        assert!(
            rt.tool_set_change(vec![a.clone(), b.clone()]).is_none(),
            "整表不变不报"
        );

        let a_desc = def("a", "新说明", serde_json::json!({ "type": "object" }));
        let (added, removed) = rt
            .tool_set_change(vec![a_desc.clone(), b.clone()])
            .expect("描述变化要报");
        assert_eq!(added, vec![a_desc.clone()]);
        assert_eq!(removed, vec![a.clone()]);

        let a_schema = def(
            "a",
            "新说明",
            serde_json::json!({ "type": "object", "properties": { "x": {} } }),
        );
        let (added, removed) = rt
            .tool_set_change(vec![a_schema.clone(), b.clone()])
            .expect("schema 变化要报");
        assert_eq!(added, vec![a_schema.clone()]);
        assert_eq!(removed, vec![a_desc.clone()]);

        let (added, removed) = rt
            .tool_set_change(vec![b.clone(), a_schema.clone()])
            .expect("顺序变化也要报");
        assert_eq!(added, vec![b.clone(), a_schema.clone()]);
        assert_eq!(removed, vec![a_schema.clone(), b]);
    }
}
