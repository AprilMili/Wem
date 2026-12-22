//! HTTP/WS 适配层。
//!
//! 将 wem-agent 与 wem-knowledge 的能力暴露为 HTTP（health / assets）+ WS JSON-RPC
//! （agent / settings / audio / knowledge）。依赖这两个 crate（纯逻辑）+ axum；
//! 本 crate 只做适配和错误翻译，不含业务逻辑。
//!
//! 目录按变化理由分组：api 是接入层（线上形状、唯一的路由表、错误翻译）、
//! config 是配置链（读写与原子落盘、校验、热重载）、knowledge 是知识与会话的
//! 用例入口、process 是进程层面的兜底（日志、子进程收尾、无连接时退休）。

#![warn(unreachable_pub)]

// 库的外部消费者：wem 主二进制（daemon_main::run_daemon）与集成测试
//（daemon_main::serve 起一个真实服务，从 WS 握手走完整链路）；
// 其余模块都是服务模式的内部构件，不进公共 API 面
pub mod daemon_main;
pub use api::ServingDaemon;

mod api;
mod config;
mod init;
mod knowledge;
mod mcp_align;
mod process;
mod state;

#[cfg(test)]
mod tests;

pub(crate) use state::DaemonState;
