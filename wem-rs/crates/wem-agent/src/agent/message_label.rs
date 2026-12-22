//! 业务自己的消息记录种类标签（core 的 Custom 开放档）。
//!
//! 标签串就是落库与出线写的那个值：库里的老行写的就是它，换个说法不换数据。

/// 子 agent 发给主 agent 的消息（主动消息或状态通知）。线上那份是 wem-protocol 的 MessageKind::SubAgent
pub const SUB_AGENT_REPORT: &str = "sub_agent";
