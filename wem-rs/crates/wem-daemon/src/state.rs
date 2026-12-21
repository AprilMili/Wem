//! WS 共享状态。
//!
//! 会话请求类型（CreateSessionRequest）在 wem-protocol。

use std::sync::Arc;

use wem_agent::agent::SessionRegistry;

use crate::mcp_align::McpAligner;

pub(crate) struct DaemonState {
    pub session_manager: Arc<SessionRegistry>,
    /// MCP 对齐的投递端：配置热重载与设置页保存只把最新期望投进来就返回，
    /// 连接与发现的账由它背后那条循环付（McpRegistry 住在循环里）
    pub mcp_align: McpAligner,
}
