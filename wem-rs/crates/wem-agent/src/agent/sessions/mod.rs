//! 会话域：一个文件一个概念，文件名即内容。
//!
//! 会话是一个房间，名下成员（一个主 agent + 若干子 agent）平铺在 Session 的
//! 成员登记表里；组织归房间，AgentRuntime 是纯执行实体。
//!
//! 边界：SessionRegistry 管所有会话与装配（集合），Session 管单个会话的一切
//!（状态）；命令层只负责「装载到这一个人身上，再把结果/错误翻译回去」。会话的
//! 通道比 Session 对象活得长：卸载不是断订阅，只是把 runtime 换出内存。
//! 执行实体 AgentRuntime 在 agent::runtime，内存上下文在 ContextManager；
//! 数据在 agent_messages / sessions 表。

pub mod agent_key;
pub mod agent_message_log;
pub mod agent_tools;
pub mod args_normalizer;
pub mod artifact_store;
pub mod catalog;
pub(crate) mod channels;
pub mod commands;
pub mod control;
pub mod edit_snapshot;
pub mod fingerprint_store;
pub mod inbound_source;
pub mod maintenance;
pub mod message_label;
pub mod notice_bus;
pub mod prompt_text;
mod recorder;
pub mod registry;
pub mod runtime_config;
pub mod session;
pub mod session_deps;
pub mod types;

pub(crate) use args_normalizer::args_normalizer;

pub use agent_key::{MAIN_AGENT_ID, role_of};
pub use edit_snapshot::{SnapshotManifest, SnapshotStore};
pub use fingerprint_store::FileFingerprintStore;
pub use inbound_source::InboundSource;
pub use notice_bus::{Notice, NoticeBus, NoticeReceiver, interruption_notice};
pub(crate) use recorder::SessionRecorder;
pub use registry::SessionRegistry;
pub use runtime_config::RuntimeConfig;
pub use types::{
    DirectoryEntry, DirectoryListing, FileReadError, FileReadResult, FileWriteConflict,
    FileWriteOutcome, ReloadSummary, ResolveQuestionError, SnapshotError, StartChatError,
};
