//! ContextManager — 循环与运行时面前的上下文接口。
//!
//! 上下文怎么装配、怎么压缩、怎么计量是实现的事（wem-agent 的 agent::context）；
//! 内核在这里只说清它要问的几类问题：这一步发给模型什么（assemble / preview）、
//! 消息怎么进有效视图（append / set / messages / checkpoint）、占了多少
//!（snapshot / calibrate）、超窗怎么恢复、后台压缩在哪些固定点触发。
//!
//! 实现由装配方经 RuntimeDeps 的出生工厂（ContextManagerFactory）交进来，
//! 内核不认识具体类型。锁在实现内部：方法都是 &self，调用方只拿共享句柄。

use std::sync::Arc;

use crate::agent::message::AgentMessage;
use crate::model::ModelApi;
use crate::model::vocabulary::Usage;
use tokio_util::sync::CancellationToken;

use super::context_policy::{ContextPolicy, UserContext};
use super::context_usage::UsageSamples;
use super::model_context::{AssembleRequest, ContextPreview, ModelContext, PreviewRequest};

/// 上下文管理器的共享句柄。锁在实现内部：组装（含 provider 长 await）期间
/// 其余调用照常排队，审批 / 去重等运行时操作不被阻塞
pub type ContextHandle = Arc<dyn ContextManager>;

/// 上下文管理器。三个压缩入口（schedule_compaction / take_stalled_notice /
/// recover_overflow）是循环面前的唯一出口：触发点、压不动警告、超窗恢复
/// 全在实现里，循环只在这几个固定的点叫它
#[async_trait::async_trait]
pub trait ContextManager: Send + Sync {
    // ─── 有效消息视图（持久消息记录的内存派生） ───────────────────────

    /// 追加一条消息（用户输入 / 工具结果 / 助手回复）。
    /// 写日志由调用方经 persist 完成（消息记录唯一写路径），本方法只动内存上下文
    async fn append_message(&self, message: AgentMessage);
    /// 恢复 / 回退时整表替换（effective_messages 的重放产物喂进来）
    async fn set_messages(&self, messages: Vec<AgentMessage>);
    /// 有效消息列表（消息全程带来源）
    async fn messages(&self) -> Vec<AgentMessage>;
    /// 可转交给另一个 Agent 的上下文（fork 用）。
    ///
    /// fork 发生在工具执行过程中时，当前消息可能含尚未拿到结果的 tool_use。
    /// 转交前统一修复配对并移除空壳消息；目标 Agent 的上下文额度仍由
    /// 目标管理器自己应用
    async fn transferable_messages(&self) -> Vec<AgentMessage>;
    /// 对话清空（/clear）：内存上下文、计量、压缩状态、待注入队列一起归零。
    /// 策略 / 用户上下文 / 环境基线是会话属性，不清
    async fn clear_conversation(&self);

    // ─── 会话级输入与策略 ─────────────────────────────────────────────

    /// 用户上下文（环境层的来源）
    async fn user_context(&self) -> UserContext;
    /// 更新用户上下文（update_context RPC 写这里）
    async fn set_user_context(&self, ctx: UserContext);
    /// 写入子 agent 占用摘要（会话在成员名单变化时调用；空串 = 不显示）。
    /// 高频写入：拿不到内部锁就跳过，错过这轮下一轮补上
    async fn set_agent_roster(&self, summary: String);
    /// 当前生效策略（会话覆盖或全局默认）
    async fn policy(&self) -> ContextPolicy;
    /// 这个 agent 的策略：会话覆盖（None = 用全局默认）
    async fn policy_for(&self, override_policy: Option<&ContextPolicy>) -> ContextPolicy;
    /// 当前生效的上下文额度（工具结果截断等预算派生从它取）
    async fn context_budget_tokens(&self) -> u32;
    /// 设置当前 Agent 的有效上下文额度。模型窗口与角色额度已由调用方取最小值；
    /// 额度变化会作废旧代际的待应用压缩结果
    async fn set_context_budget_tokens(&self, next: u32);

    // ─── 组装 ─────────────────────────────────────────────────────────

    /// Step 前组装：应用就绪压缩、做预算兜底、准备环境与工具。永远不带
    /// 超限上下文去调 Provider
    async fn assemble(&self, req: AssembleRequest) -> Result<ModelContext, String>;
    /// 只读预览下一次 Step 的组装输入：不执行压缩、不修改环境基线、不调用模型
    async fn preview(&self, req: PreviewRequest) -> Result<ContextPreview, String>;

    // ─── 计量 ─────────────────────────────────────────────────────────

    /// 计量校准：provider 返回真实 usage 时对账（估算漂移纠正）。
    /// 调用方必须先过滤空回报（model::vocabulary::has_any）
    async fn calibrate(&self, usage: Usage);
    /// 占用快照：TUI ctx% 与 AgentUpdate::Usage 的单一来源（含后台压缩状态）
    async fn snapshot(&self) -> UsageSamples;

    // ─── 压缩 ─────────────────────────────────────────────────────────

    /// 手动压缩（/compact）：追加 boundary（消息记录）+ 折叠内存上下文。
    /// 失败返回 Err（上下文与消息记录保持原样），原因展示给用户
    async fn compact(&self, api: &dyn ModelApi) -> Result<(), String>;
    /// 触发点（用量校准后 / 装配出口估算后）：过了压缩线就起后台摘要，下个
    /// step 边界应用。去重、压不动上限、压缩模型路由都在实现里；
    /// run_api 是本轮正在用的接口（压缩模型没配就沿用），compact_api 是
    /// 业务配好的压缩接口
    async fn schedule_compaction(
        &self,
        run_api: &Option<Arc<dyn ModelApi>>,
        compact_api: Option<&Arc<dyn ModelApi>>,
    );
    /// 装配出口：压不动的警告取一次（取走即清）
    async fn take_stalled_notice(&self) -> Option<String>;
    /// 超窗恢复：填账 → 就地压缩。返回是否压成；没压成由调用方走普通失败路径
    async fn recover_overflow(&self, api: &dyn ModelApi) -> bool;
}

/// 一次出生给上下文管理器的输入：内核知道的全部事实。
/// 实现侧的长生命周期依赖（文案、探针、persist、压缩策略）由工厂自己持有
pub struct ContextManagerInit {
    /// 出生时生效的策略（fork 带来的或会话覆盖 / 全局默认）
    pub policy: ContextPolicy,
    /// 上下文额度（模型窗口与角色额度已由调用方取最小值）
    pub context_budget_tokens: u32,
    /// 用户上下文（fork 从被克隆方带过来；新建是默认值）
    pub user_context: UserContext,
    /// 初始有效消息（恢复或 fork 带来的重放产物）
    pub initial_context: Vec<AgentMessage>,
    /// 作用域级生命周期令牌：后台维护任务（后台压缩）挂它，销毁作用域时取消。
    /// 与轮级取消令牌分工——轮级 abort 不取消维护任务
    pub scope_cancel: CancellationToken,
}

/// 上下文管理器的出生工厂：装配方把自己的实现交进来（RuntimeDeps.context_factory）。
/// 每个 agent 出生都经它造一个新的（fork 也是一次出生）——状态各自独立，不共享
pub trait ContextManagerFactory: Send + Sync {
    fn create(&self, init: ContextManagerInit) -> ContextHandle;
}
