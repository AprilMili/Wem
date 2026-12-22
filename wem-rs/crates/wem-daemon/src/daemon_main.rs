//! daemon 模式入口 — wem daemon 子命令的实现
//!
//! 常驻进程：持有 AgentRuntime + SQLite + 工具注册表，是唯一的状态权威。
//! TUI（wem）和桌面端（Electron）都是它的客户端，通过 WebSocket 连接。
//! 生命周期由客户端驱动：客户端全部断开、又没有活干，连续空置一段时间后自动退休
//! （process/retirement 的 retirement_watchdog）——不脱离客户端独立存在。

use crate::process::{logging, process_lifetime};

pub async fn run_daemon(host: &str, port: u16) -> Result<(), std::io::Error> {
    logging::init();
    process_lifetime::install();
    let ctx = crate::init::init().await;
    // wem.json 变更自动热重载（endpoints/hooks 下一轮 loop 生效，无感）
    crate::config::hot_reload::spawn(ctx.daemon_state.clone());
    let addr = format!("{host}:{port}");
    crate::api::run_server(&addr, ctx).await
}

/// 启动一个服务中的 daemon：完整初始化（配置、数据库、内核、知识库）后在 bind 上
/// 监听，交回地址与停机开关。
///
/// 发现文件与退休看门狗是常驻进程的生命周期，在 run_daemon 那一侧；这里只把服务
/// 起起来，供集成测试从公开入口走完整链路（WS 握手 → RPC → 落库/落盘）
pub async fn serve(bind: &str) -> Result<crate::ServingDaemon, std::io::Error> {
    let ctx = crate::init::init().await;
    let listener = tokio::net::TcpListener::bind(bind).await?;
    crate::api::server::serve_bound(listener, ctx).await
}
