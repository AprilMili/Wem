//! 装配：决定这一步发给模型什么。
//!
//! pipeline 是有状态的那半（应用就绪压缩、采环境、装 system、触线压缩），
//! composer 是纯的那半（出口折叠与验证、冻结估算），整份 ModelContext →
//! ProviderInput 的投影在那里，循环只经它拿 system 与 messages。
//! 逐条消息 → Provider 的投影在顶层 projection（压缩阶段也用它拼摘要前缀）。

pub(super) mod composer;
pub(super) mod environment;
pub use environment::EnvironmentSnapshot;
pub(super) mod folder_doc;
pub(super) mod pipeline;
pub(super) mod probe;

mod repeat_results;
mod system;

pub(crate) use composer::ProviderInput;
pub use composer::{ContextProject, ContextProjector};
pub use probe::EnvironmentProbe;
