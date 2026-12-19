//! 消息记录 — 内核这一侧的「一条消息」，它用的词汇，以及往消息记录里写什么。
//!
//! sender 与 kind 各有同名的一份出线在 wem-protocol，由 daemon 投影。

mod history;
mod kind;
mod message;
mod sender;
mod write;

pub use history::{HistoryAction, RunEnded, RunOutcome};
pub use kind::MessageKind;
pub use message::AgentMessage;
pub use sender::MessageSender;
pub use write::{HistoryWrite, InputCommand, InputPersistFn, PersistFn};
