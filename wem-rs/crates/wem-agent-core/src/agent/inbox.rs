//! 收件箱 — 投递给 agent 的输入：谁发的、什么时候生效、排队时是什么样。
//!
//! 队列本身与投递点（step 边界）在 runtime/agent.rs。内核只认「一条输入 +
//! 优先级 + 投递时机 + 出线要用的事实」——来源有哪几档（用户/任务/汇报…）
//! 是业务词汇，由业务在投递前翻成这里的形状。出线的那一份在 wem-protocol
//! 的 wire/agent/run，由 daemon 投影。

use crate::agent::message::AgentMessage;

/// 来源的业务事实（投递前由业务算好）：种类名是出线查表的键，内核只搬运。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputOrigin {
    /// 种类名（业务词汇）：出线投影按它认，内核不解释
    pub kind: String,
    /// 业务身份（任务 id、另一个 agent 的 id 这类）：内核只搬运，不认识它
    pub id: Option<String>,
    /// 显示名（可缺）：内核只搬运，不认识它
    pub display_name: Option<String>,
}

/// 投递档位：这条输入最早什么时候能进窗口
/// Serialize：排队账由业务的记录实现落盘，重启恢复按它判投递时机
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryTiming {
    /// 并入当前轮：下一个 step 边界
    NextStep,
    /// 等本轮结束：模型不再要工具时；队列非空就续跑
    #[default]
    NextTurn,
}

/// 排队区的一条输入：条目 + 优先级 + 时机 + 出线要用的事实。
/// 排序按 priority（越小越先消费），投递按 timing，事件与展示按 origin。
#[derive(Debug, Clone)]
pub struct QueuedInput {
    pub message: AgentMessage,
    /// 队列内排序权重：越小越先被消费（各档的取值是业务词汇）
    pub priority: u8,
    pub timing: DeliveryTiming,
    pub origin: InputOrigin,
}
