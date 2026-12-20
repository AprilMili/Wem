//! 工具平台：Tool trait、声明面、参数解析、调用环境与结果、登记表、可见性、
//! 编辑守卫接口、读追踪接口、编辑快照与组装出口的结果配对。
//!
//! 平台不认识任何具体工具：具体工具与外部来源的客户端（mcp）在 wem-agent，
//! 装配期由业务注册。
//!
//!（agent 管理工具在会话域：sessions/agent_tools.rs）

mod layer;
pub mod question;
pub mod tool_source;

pub use layer::artifact::{ArtifactError, ArtifactStore, MemoryArtifactStore};
pub use layer::pairing::{sanitize_model_messages, sanitize_transferred_messages};
pub use layer::{args, context, interface, registry, result};
pub(crate) use layer::{spec, tool_surface};

pub use args::model_input;
pub use context::{
    AskSink, EventSink, SourceViewSource, ToolContext, ToolEnv, ToolIdent, ToolResources,
};
pub use interface::Tool;
pub use interface::{FsTool, ShellTool};
pub use interface::{parse_tool_args, schema_for};
pub use registry::{ToolEntry, ToolHandler, ToolOrigin, ToolRegistry};
pub use result::{Outcome, ToolResult, plain_summary};
pub use spec::{SourceStatus, SourceView, ToolOperationView, ToolSpec};
pub use tool_surface::{AgentToolSet, AllTools, ToolSurface, is_core_source};
