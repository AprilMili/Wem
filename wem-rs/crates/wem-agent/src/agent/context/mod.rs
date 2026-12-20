//! 每个 Agent 的上下文域：装配、压缩、计量，一条单向数据流
//!
//! manager 是状态所有者（策略、用量状态、压缩状态、有效消息视图）并实现内核的
//! ContextManager trait，fold 是它持有的有效消息，view 是预览的读模型。trait 与
//! 它的请求/产物形状（ModelContext、AssembleRequest、UsageSamples、
//! ContextPolicy…）住在内核（wem_agent_core::agent::runtime），这里只有实现。
//!
//! 出线（ContextSnapshot / Usage 事件）由 daemon 投影：这里只有内核形状。

mod assembly;
pub mod compaction;
mod fold;
mod manager;
mod metering;
pub mod probe;
mod view;

pub(crate) use manager::ContextManagerDeps;
pub use probe::{EnvironmentProbe, FixedProbe, GitProbe};
pub use view::{ContextStats, ContextView};
