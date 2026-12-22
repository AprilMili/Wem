//! storage — 记录与文件状态：消息记录的写命令与读侧折叠、三种记录器、编辑快照、
//! 读追踪、工具产物存储、文件指纹存储、消息日志的读模型、原子写。
//! 只许依赖 wem_agent_core、crate::text、crate::time、crate::repo（读写库那一侧）；
//! 不认识会话、工具、上下文，也不自己找路径：根目录一律由调用方传进来。

pub mod artifact_store;
mod atomic_write;
pub mod edit_snapshot;
pub mod file_tracker;
pub mod fingerprint_store;
pub mod history;
pub mod jsonl;
pub mod message_log;
pub mod recorder;

pub use artifact_store::FileArtifactStore;
pub(crate) use atomic_write::write_atomic;
pub use edit_snapshot::{SharedSnapshots, SnapshotEntry, SnapshotManifest, SnapshotStore};
pub(crate) use file_tracker::{FileReadTracker, ReadTracker};
pub use fingerprint_store::FileFingerprintStore;
pub use history::{HistoryAction, HistoryWrite, InputCommand, InputPersistFn, PersistFn};
pub use jsonl::{JsonlRecorder, load_initial_context};
pub use message_log::{AgentMessageLog, MessageRecord, MessageSearchHit};
pub(crate) use recorder::SessionRecorder;
