//! 会话层与应用层的公共 API。
//!
//! 内核（领域与执行）在 wem-agent-core；本 crate 放组件、装配与产品（会话编排、
//! 落库、音频）。time 在内核，按原路径再导出（wem_agent::time）。

#![warn(unreachable_pub)]

pub mod agent;
pub mod audio;
pub mod repo;
pub mod text;

pub use wem_agent_core::agent::time;

#[cfg(test)]
mod tests;
