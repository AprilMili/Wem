//! 业务自己的消息记录种类标签（core 的 Custom 开放档）。
//!
//! 标签串就是落库与出线写的那个值：出线不改写它们，界面按标签分呈现。

/// 子 agent 发给主 agent 的消息（主动消息或状态通知）
pub const SUB_AGENT_REPORT: &str = "sub_agent";
/// 后台任务完成 / 失败
pub const TASK: &str = "task";
/// 后台任务的周期进度（只在有新增输出时报）
pub const TASK_PROGRESS: &str = "task_progress";
/// 定时唤醒（agent 自己设的提醒）
pub const TIMER: &str = "timer";
