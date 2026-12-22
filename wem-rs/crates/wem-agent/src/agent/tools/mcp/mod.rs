//! MCP (Model Context Protocol) 客户端接入。
//!
//! 一条链路：mcp_registry::sync() 让已连接的 server 集合与配置对齐（daemon 启动与
//! 配置热重载走同一个入口），握手结果里声明的能力面决定装哪些工具（tools 一直都在，
//! resources 与 prompts 声明了才有）。工具名一律 mcp__{server}__{name}；server 推
//! list_changed 时把整组工具原子替换进注册表；连接、发现、调用各有耗时上界。
//!
//! 平台事实：Windows 上命令要按 PATH + PATHEXT 补全（npx 实为 npx.cmd，不补全
//! 就一律 program not found）。

mod command;
mod mcp_capabilities;
mod mcp_process;
mod mcp_registry;
mod mcp_server_config;
mod mcp_sync;
mod pagination;
mod prompts;
mod resources;
mod transport;

pub use mcp_registry::McpRegistry;
pub use mcp_server_config::McpServerConfig;
