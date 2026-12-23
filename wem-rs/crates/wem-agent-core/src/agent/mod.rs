//! Agent Core — 内核的对象结构（领域 + 执行）。
//!
//! 每条边界只做一半：具体工具与 mcp 客户端、环境探针的实现、后台作业的起与停、
//! 会话层与应用层、上下文的有状态编排（装配管线、调模型的摘要、后台任务、
//! 管理器）与文案都在 wem-agent；上下文的规则在 agent::context；出线形状由
//! daemon 投影。

pub mod background;
pub mod context;
pub mod estimate;
pub mod events;
pub mod hook;
pub mod inbox;
pub mod message;
pub mod permission;
pub mod runtime;
pub mod time;
pub mod tools;

pub use runtime::{AgentRuntime, PendingInteraction};
