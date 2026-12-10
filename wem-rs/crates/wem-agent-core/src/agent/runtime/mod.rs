//! 执行域：执行实体、循环本体、工具执行段。
//!
//! tool_gate 是一次工具调用的唯一入口（权限 → 并发与超时 → 执行 → 审计）；
//! panic 隔离出口的文案提取在 error.rs，循环、工具闸门、会话通知层共用。
//!
//! 账本的形状在 agent::ledger、落盘在 wem-agent 的会话层，上下文组装在
//! agent::context——本域只管「跑起来」。

pub use model_router::ModelRouter;
pub use model_router::{RouteFailure, TurnModel};

pub mod agent;
pub mod checkpoint;
pub mod error;
pub mod interaction_slot;
pub mod loop_runner;
pub mod model_router;
pub mod request_ledger;
pub mod resources;
pub mod tool_batch;
pub mod tool_gate;

pub use agent::RuntimeDeps;
pub use agent::{
    AgentRunState, AgentRuntime, AgentRuntimeInit, ApprovalRequest, Delivered, Delivery,
    DoneCallback, PendingInteraction, PendingMessage, QuestionRequest, RunCompletion, RunHandle,
    RuntimeGlobals, WorkLease,
};
pub use error::AgentError;
pub use resources::ExecutionResources;
