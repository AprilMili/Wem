//! 工具平台：Tool trait、声明面、参数解析、调用环境与结果、登记表、可见性、
//! 账上事实的快照与组装出口的结果配对。
//!
//! 平台不认识任何具体工具：具体工具与外部来源的客户端（mcp）在 wem-agent，
//! 装配期由业务注册。
//!
//!（agent 管理工具在会话域：sessions/agent_tools.rs）

mod layer;
pub mod question;
pub mod tool_source;

pub use layer::agent_tool_set::AgentToolSet;
pub use layer::artifact_store::{ArtifactError, ArtifactStore, MemoryArtifactStore};
pub use layer::context_facts::ContextFacts;
pub use layer::pairing::{sanitize_model_messages, sanitize_transferred_messages};
pub(crate) use layer::spec;
pub use layer::{interface, result, tool_args, tool_context, tool_registry};

pub use interface::Tool;
pub use interface::{FsTool, ShellTool};
pub use interface::{parse_tool_args, schema_for};
pub use result::{Outcome, ToolResult};
pub use spec::{SourceStatus, SourceView, ToolOperationView, ToolSpec};
pub use tool_args::model_input;
pub use tool_context::{AskSink, ToolContext, ToolEnv, ToolIdent, ToolResources};
pub use tool_registry::{ToolEntry, ToolHandler, ToolOrigin, ToolRegistry};
pub use tool_source::is_core_source;
