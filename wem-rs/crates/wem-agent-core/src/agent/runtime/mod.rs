//! 执行域：执行实体、循环本体、工具执行段。
//!
//! 上下文管理的接口住在这里（trait ContextManager 与它的请求/产物形状），
//! 实现由装配方经组件集 ComponentSet 的出生工厂交进来——装配、压缩、计量的实现
//! 在 wem-agent 的 agent::context。
//! 装配方法也在这里：ComponentSet（每个字段是一个协议的实现）、AgentProfile（不算
//! 组件的出生档案）、Agent 句柄（出生、投递、问答、运行中换组件）。
//! tool_gate 是一次工具调用的唯一入口（权限 → 并发与超时 → 执行 → 审计）；
//! panic 隔离出口的文案提取在 error.rs，循环、工具闸门、会话通知层共用。
//!
//! 一条消息的原子形状在 agent::message、Run 的终态事实在本域 run_ended、
//! 落盘在 wem-agent 的会话层——本域只管「跑起来」。

pub mod context_entry;
pub mod context_manager;
pub mod context_policy;
pub mod context_usage;
pub mod model_context;
pub mod provider_input;

pub use model_selector::{FixedModel, ModelSelector, ResolveFailure};
pub use occupation::RunOccupancy;

pub mod agent;
pub mod agent_handle;
pub mod component_set;
pub mod error;
pub mod interaction_slot;
pub mod loop_runner;
pub mod model_selector;
pub mod occupation;
pub mod profile;
pub mod recorder;
pub mod request_ledger;
pub mod resources;
pub mod run_ended;
pub mod stats_sink;
pub mod tool_batch;
pub mod tool_gate;

pub use agent::{
    AgentRunState, AgentRuntime, ApprovalRequest, Delivered, Delivery, DoneCallback,
    PendingInteraction, PendingMessage, QuestionRequest, RunCompletion, RunHandle, WorkLease,
};
pub use agent_handle::{Agent, Reply};
pub use component_set::{ComponentHandle, ComponentSet};
pub use context_entry::{ContextEntry, ContextType};
pub use context_manager::{
    CompactMode, ContextHandle, ContextManager, ContextManagerFactory, ContextManagerInit,
};
pub use context_policy::{
    ContextPolicy, DEFAULT_MAX_CONTEXT_TOKENS, UserContext, effective_context_budget_tokens,
};
pub use context_usage::{CompactStatus, UsageSample, UsageSamples};
pub use error::AgentError;
pub use model_context::{AssembleRequest, ContextPreview, ModelContext, PreviewRequest};
pub use profile::AgentProfile;
pub use provider_input::{ContextProjector, ProviderInput};
pub use recorder::{
    InMemoryRecorder, ModelOutputFact, RecorderBoundary, RecorderError, RunRecorder,
    ToolResultFact, ToolUseFact,
};
pub use resources::ExecutionResources;
pub use run_ended::{RunEnded, RunOutcome};
pub use stats_sink::{MemoryStats, StatsSink};
