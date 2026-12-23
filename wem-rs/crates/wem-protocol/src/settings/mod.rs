//! 配置文件的形状 —— wem.json 能写下的东西。
//!
//! 前端（TUI 的配置表单、桌面端的设置页）按这些形状渲染表单，读写都走
//! agent.config.read / agent.config.write 的配置文件原文。形状跨进程，两边都要
//! 照它拼 JSON，所以它住在接口层。
//!
//! 不在这里的是规则：取值合法性（config/validate）、打码与还原（config/validate
//! 的 is_masked_key 与 api/methods/secrets）、缺省值的计算与落盘（config/file）
//! 都在写文件的那一端，即 wem-daemon。

mod audio_config;
mod context_limits;
mod context_manager_config;
mod hook;
mod mcp_server;
mod provider;
mod secrets;
mod wem_config;

pub use audio_config::{AudioBackend, AudioConfig, AudioProvider};
pub use context_limits::ContextLimits;
pub use context_manager_config::ContextManagerConfig;
pub use hook::{HookConfig, HookEvent};
pub use mcp_server::McpServerConfig;
pub use provider::{
    EndpointInfo, ModelApiKind, ModelCapabilities, ModelCost, ModelInfo, ModelInput,
    ThinkingLevelConfig, ToolUpdateConfig, normalize_model,
};
pub use secrets::MASKED_KEY_PREFIX;
pub use wem_config::{
    AgentSettings, CompactionConfig, Config, DatabaseConfig, HarnessConfig, HarnessConfigTable,
    RouteConfig,
};
