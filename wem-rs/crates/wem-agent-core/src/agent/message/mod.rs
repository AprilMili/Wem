//! 一条消息的原子形状：AgentMessage 与它的 kind。
//!
//! 出线的同名形状（MessageView / MessageKind）在 wem-protocol，由 daemon 投影。
//! 消息记录的写入指令与读侧折叠（HistoryWrite / HistoryAction）是业务侧的
//! agent::storage::history；Run 的终态事实在 agent::runtime::run_ended。

mod agent_message;
mod message_kind;

pub use agent_message::AgentMessage;
pub use message_kind::MessageKind;
