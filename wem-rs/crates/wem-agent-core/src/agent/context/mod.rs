//! 每个 Agent 的上下文域：装配、压缩、计量，一条单向数据流
//!
//! 顶层只放状态与产物形状：manager 是状态所有者（策略、用量状态、压缩状态、
//! 有效消息视图），fold 是它持有的有效消息。projection 是消息发给 Provider 的形状，
//! 装配与压缩两个阶段共用。
//!
//! 出线（ContextSnapshot / Usage 事件）由 daemon 投影：这里只有内核形状。

mod assembly;
pub mod compaction;
mod entry;
mod fold;
mod manager;
mod metering;
mod policy;
pub(crate) mod projection;
mod view;

pub(crate) use crate::agent::estimate::{estimate_text_tokens, estimate_tool, tokens_to_chars};
pub(crate) use assembly::ProviderInput;
pub use assembly::{ContextProject, ContextProjector, EnvironmentProbe, EnvironmentSnapshot};
pub use compaction::CompactStatus;
pub use compaction::SummaryRequest;
pub use compaction::transform::{ContextCompactor, ContextTransform};
pub use entry::ContextEntry;
pub use entry::ContextType;
pub use manager::EnvironmentDelta;
pub use manager::UserContext;
pub use manager::{AssembleRequest, ContextManager, ContextPreview, ModelContext, PreviewRequest};
pub use metering::limits::effective_context_budget;
pub use metering::limits::{ContextLimits, DEFAULT_MAX_CONTEXT_TOKENS};
pub use metering::usage::{UsageSample, UsageSamples};
pub use policy::ContextPolicy;
pub use view::{ContextStats, ContextView};
