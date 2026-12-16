//! Agent Core — 内核的对象结构（领域 + 执行）。
//!
//! 每条边界只做一半：具体工具与 mcp 客户端、环境探针的实现、后台作业的起与停、
//! 会话层与应用层都在 wem-agent；出线形状由 daemon 投影。

pub mod background;
pub mod context;
pub(crate) mod estimate;
pub mod events;
pub mod hook;
pub mod inbox;
pub mod ledger;
pub mod model;
pub mod permission;
pub mod prompt_text;
pub mod runtime;
pub mod time;
pub mod tools;

pub use model::{ModelCapabilities, ModelCost, ModelInput};
pub use runtime::{AgentRuntime, PendingInteraction};
