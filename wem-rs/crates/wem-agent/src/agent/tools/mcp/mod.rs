//! MCP (Model Context Protocol) 客户端接入。
//!
//! 一条链路：sync() 让已连接的 server 集合与配置对齐（daemon 启动与配置热重载走
//! 同一个入口），握手结果里声明的能力面决定装哪些工具（tools 一直都在，resources
//! 与 prompts 声明了才有）。工具名一律 mcp__{server}__{name}；server 推
//! list_changed 时把整组工具原子替换进注册表；连接、发现、调用各有耗时上界。
//!
//! 平台事实：Windows 上命令要按 PATH + PATHEXT 补全（npx 实为 npx.cmd，不补全
//! 就一律 program not found）。

mod capabilities;
mod command;
mod pagination;
mod prompts;
mod registry;
mod resources;
mod transport;

pub use registry::{McpRegistry, McpServerConfig};
