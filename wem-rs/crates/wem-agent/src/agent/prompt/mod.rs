//! prompt — 文案组件：装配上下文用的 AssemblyPrompt 与产品默认措辞 DefaultPrompt。
//! 只许依赖 wem_agent_core；不认识会话、上下文、工具。

mod assembly;
mod default;

pub use assembly::{
    AssemblyPrompt, ContextOverflow, EnvironmentSnapshot, FoldDigest, OverflowCause, SubAgentState,
    TaskLine,
};
pub use default::DefaultPrompt;
