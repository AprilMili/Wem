//! ContextManager — 循环与运行时面前的上下文接口，按谁来问分三组。
//!
//! 上下文怎么装配、怎么压缩、怎么计量是实现的事（wem-agent 的 agent::context）；
//! 内核在这里只说清它要问的几类问题：
//! - 账：消息怎么进有效视图（会话与 fork 问）
//! - 组装：这一步发给模型什么（循环问）
//! - 维护：压缩在固定点怎么触发、占了多少（循环与会话的手动压缩问）
//!
//! 管理器不保管 agent 的设置：策略、额度、用户上下文、名册都是每一步随组装请求
//! 进来的输入，由运行时持有。压缩的三个入口（后台触发、手动、超窗恢复）合成一个
//! 方法加一个模式枚举：三种调用是三件事，用枚举区分，不用三个方法。
//!
//! 实现由装配方经组件集 ComponentSet 的出生工厂（ContextManagerFactory）交进来，
//! 内核不认识具体类型。锁在实现内部：方法都是 &self，调用方只拿共享句柄。

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::agent::message::AgentMessage;
use crate::agent::runtime::context_usage::UsageSamples;
use crate::agent::runtime::model_context::{
    AssembleRequest, ContextPreview, ModelContext, PreviewRequest,
};
use crate::model::ModelApi;
use crate::model::vocabulary::Usage;

/// 上下文管理器的共享句柄。锁在实现内部：组装期间其余调用排队，审批 / 去重等
/// 运行时操作走运行时自己的锁，不被阻塞；压缩的模型调用不在锁里（实现保证）
pub type ContextHandle = Arc<dyn ContextManager>;

/// 压缩的三种调用
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactMode {
    /// 触发点（用量校准后 / 装配出口估算后）：过了压缩线就起后台摘要，下个 step
    /// 边界应用。去重、压不动上限、压缩模型用哪个接口都在实现里；run_api 是本轮
    /// 正在用的接口，压缩模型没配时沿用。不起也不报错
    Background,
    /// 手动压缩（/compact）：同步摘要，失败返回 Err（上下文与消息记录保持原样）
    Immediate,
    /// 超窗恢复：填账 → 就地压缩；没压成不报错，返回 false
    Recover,
}

#[async_trait::async_trait]
pub trait ContextManager: Send + Sync {
    // ─── 账 ─────────────────────────────────────────────────────────

    /// 追加消息（用户输入 / 工具结果 / 助手回复）。
    /// 写日志由调用方经记录器完成（消息记录唯一写路径），本方法只动内存上下文
    async fn append(&self, messages: Vec<AgentMessage>);
    /// 恢复 / 回退时整表替换（effective_messages 的重放产物喂进来）
    async fn replace_all(&self, messages: Vec<AgentMessage>);
    /// 有效消息列表（消息全程带来源）。fork 转交前由调用方经
    /// sanitize_transferred_messages 修复配对，管理器不替它做
    async fn messages(&self) -> Vec<AgentMessage>;
    /// 对话清空（/clear）：内存上下文、计量、压缩状态、待注入队列一起归零。
    /// 环境基线是会话属性，不清
    async fn clear(&self);

    // ─── 组装 ───────────────────────────────────────────────────────

    /// Step 前组装：应用就绪压缩、做预算兜底、准备环境与工具。永远不带
    /// 超限上下文去调 Provider。策略、额度、用户上下文、名册都在请求里
    async fn assemble(&self, req: AssembleRequest) -> Result<ModelContext, String>;
    /// 只读预览下一次 Step 的组装输入：不执行压缩、不修改环境基线、不调用模型
    async fn preview(&self, req: PreviewRequest) -> Result<ContextPreview, String>;

    // ─── 维护 ───────────────────────────────────────────────────────

    /// 按模式压缩。返回是否已压成：Background 起了后台任务时为 false，结果到下一个
    /// step 边界才应用；Immediate 失败返回 Err，原因展示给用户
    async fn compact(&self, mode: CompactMode, run_api: Arc<dyn ModelApi>) -> Result<bool, String>;
    /// 装配出口：压不动的警告取一次（取走即清）
    async fn take_stalled_notice(&self) -> Option<String>;
    /// 计量校准：provider 返回真实 usage 时对账（估算漂移纠正）。
    /// 调用方必须先过滤空回报（model::vocabulary::has_any）
    async fn record_usage(&self, usage: Usage);
    /// 占用快照：TUI ctx% 与 AgentUpdate::Usage 的单一来源（含后台压缩状态）
    async fn usage(&self) -> UsageSamples;
}

/// 一次出生给上下文管理器的输入：内核知道的全部事实。
/// 策略与额度不在这里：它们每步随组装请求进来
pub struct ContextManagerInit {
    /// 初始有效消息（恢复或 fork 带来的重放产物）
    pub initial_context: Vec<AgentMessage>,
    /// 作用域级生命周期令牌：后台维护任务（后台压缩）挂它，销毁作用域时取消。
    /// 与轮级取消令牌分工——轮级 abort 不取消维护任务
    pub scope_cancel: CancellationToken,
}

/// 上下文管理器的出生工厂：装配方把自己的实现交进来（ComponentSet.context）。
/// 每个 agent 出生都经它造一个新的（fork 也是一次出生）——状态各自独立，不共享
pub trait ContextManagerFactory: Send + Sync {
    fn create(&self, init: ContextManagerInit) -> ContextHandle;
}
