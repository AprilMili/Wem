//! 应用层（内核在 wem-agent-core）：组件按能力分模块（catalog、prompt、context、
//! storage、tools），装配在 assembly，产品在 sessions。

pub mod agent_kind;
pub mod assembly;
pub mod catalog;
pub mod config;
pub mod context;
pub mod hook;
pub mod message;
pub mod message_index;
pub mod message_label;
pub mod permission;
pub mod process;
pub mod prompt;
pub mod sessions;
pub mod stats;
pub mod storage;

pub mod tasks;
pub mod tools;

// 内核按原路径转出：wem_agent::agent::{runtime, events, ...}。上下文的实现
// 在本 crate 的 agent::context（内核只有 trait），工具域三件与事件流按新家
// 转出（agent::tools::{question, tool_source}、agent::stats、
// agent::events::event_stream），原路径不留别名。
pub use agent_kind::AgentKind;
// daemon / TUI 从这里拿的入口（其余类型的正确入口：crate 内走 sessions:: 全路径，
// 客户端走 wem-protocol）
pub use sessions::SessionRegistry;
pub use wem_agent_core::agent::{
    AgentRuntime, PendingInteraction, background, events, inbox, loop_prompt, runtime,
};
