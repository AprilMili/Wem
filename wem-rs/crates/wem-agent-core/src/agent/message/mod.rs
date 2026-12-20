//! 一条消息的原子形状：AgentMessage 与它的 kind / sender。
//!
//! sender 与 kind 各有同名的一份出线在 wem-protocol，由 daemon 投影。
//! 消息记录的写入指令与读侧折叠（HistoryWrite / HistoryAction）是业务侧的
//! agent::storage::history；Run 的终态事实在 agent::runtime::run_ended。

mod kind;
mod message;
mod sender;

pub use kind::MessageKind;
pub use message::AgentMessage;
pub use sender::MessageSender;
