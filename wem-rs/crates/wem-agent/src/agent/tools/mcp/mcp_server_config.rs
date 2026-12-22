//! 单个 MCP server 的启动配置：连接时要用的事实

use std::collections::HashMap;

/// 单个 MCP server 的启动配置（内核要用的那一份；配置文件形状与合法性校验
/// 在 wem-protocol 的 settings/mcp 与 daemon 的 config/validate）。
/// 只读一次就交给连接：${VAR} 这类展开发生在建立连接时
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerConfig {
    pub name: String,
    /// stdio 形态的命令（url 为空时必填）
    pub command: String,
    pub args: Vec<String>,
    /// stdio 形态的子进程环境变量。值支持 ${VAR} 取环境变量，连接时才展开
    pub env: HashMap<String, String>,
    /// HTTP 形态：Streamable HTTP 端点（Some 时忽略 command/args/env）
    pub url: Option<String>,
    /// HTTP 形态的额外请求头（托管型 server 的鉴权头等）；stdio 形态忽略。
    /// 值支持 ${VAR} 取环境变量，同样只在建立连接时展开——明文 token 不必落盘
    pub headers: HashMap<String, String>,
}
