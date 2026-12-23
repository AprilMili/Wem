//! 每个 Agent 的上下文域：状态、编排、探针与调模型，一条单向数据流
//!
//! manager 是状态所有者（配置、用量状态、压缩状态、有效消息视图）并实现内核的
//! ContextManager trait；assembly 是编排（采集环境、加载说明书、组装 system、触线
//! 压缩，并拼出每步的报告；这一步的工具表由循环算好随请求进来，这里不认识工具箱）；
//! compaction 是读配置的判据、调模型的摘要与后台任务；
//! probe 是本机事实；view 是预览的读模型。账→有效消息、折叠、压缩边界与阈值、
//! 重复结果折叠、组装、计量这些规则住在内核（wem_agent_core::agent::context），
//! trait 与它的请求/产物形状（ModelContext、AssembleRequest、UsageSamples、
//! ContextReport、ContextManagerConfig…）也住在内核（wem_agent_core::agent::runtime），
//! 这里只有实现。
//!
//! 出线（ContextSnapshot / Usage 事件）由 daemon 投影：这里只有内核形状。

mod assembly;
mod compaction;
mod manager;
pub mod probe;
mod view;

pub(crate) use manager::ContextManagerDeps;
pub use probe::{EnvironmentProbe, FixedProbe, GitProbe};
pub use view::{ContextStats, ContextView};
