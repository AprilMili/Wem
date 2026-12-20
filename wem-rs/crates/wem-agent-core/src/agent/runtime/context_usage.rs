//! 上下文占用的读模型：快照（snapshot）的返回形状与后台压缩状态。
//!
//! 占用怎么估、怎么校准是实现的事（wem-agent 的 agent::context::metering）；
//! 这里只有循环、事件与快照消费的形状。同一个量只有这一个出口——占用不在这里
//! 之外出现第二个数字。

use crate::agent::message::MessageKind;

/// 后台压缩的状态：有没有摘要任务在跑、有没有就绪结果等 Step 边界应用。
///
/// 这一枚标记只说「跑没跑」；代际、在途任务 ID、待应用结果这些真实状态在
/// 实现内部。出线的形状由 daemon 投影。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompactStatus {
    /// 无压缩活动
    #[default]
    Idle,
    /// 后台摘要请求进行中（执行不停）
    Running,
    /// 摘要完成，等待下一个 step 边界应用
    Pending,
}

/// 最近一次 Provider usage 与当时上下文组成的观测样本：那一轮用掉多少，
/// 那一刻上下文被什么吃掉。内核侧形状，出线那份在 wem-protocol，
/// 由 daemon 逐字段翻过去。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageSample {
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cached_input_tokens: u32,
    pub cache_creation_input_tokens: u32,
    pub context_used: u32,
    pub context_budget_tokens: u32,
    pub system_tokens: u32,
    pub tools_tokens: u32,
    pub runtime_tokens: u32,
    pub messages_tokens: u32,
}

/// 用量采样（TUI ctx% 与 AgentUpdate::Usage 的单一来源）：当前占用与分账，
/// 加上最近几次 provider 单次上报的采样历史。出线的 ContextSnapshot、
/// Usage 事件与 AgentSnapshot.usage 都从这里取数——同一个量只有这一个出口。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsageSamples {
    /// 上下文已用（估算 + 校准后的值）
    pub used: u32,
    /// 上下文预算
    pub max: u32,
    /// 后台压缩状态（状态栏轻量标记）
    pub compact: CompactStatus,
    pub system_tokens: u32,
    pub tools_tokens: u32,
    pub runtime_tokens: u32,
    pub messages_tokens: u32,
    /// 按来源分账（降序；「上下文被什么吃掉了」）
    pub by_kind: Vec<(MessageKind, u32)>,
    pub tools_over_budget: bool,
    /// 最近一次真实上报的用量（None = 还没收到过任何样本——不拿 0 冒充测量）
    pub last_usage: Option<UsageSample>,
    pub recent_usage: Vec<UsageSample>,
}
