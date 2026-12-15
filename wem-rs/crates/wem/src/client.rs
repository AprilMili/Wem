//! 终端客户端模式（默认）：找到后台（没有就拉起）→ WS 连上 → 进 TUI 主循环
//!
//! 客户端不初始化任何服务端组件（provider/tools/MCP）——那是服务模式的事。

use std::path::PathBuf;
use std::sync::Arc;

use wem_tui::daemon_api::DaemonApi;

pub async fn run_tui(
    cd: Option<PathBuf>,
    trace_input: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let working_dir = super::env::resolve_working_dir(cd)?;

    // 地址来自发现文件；没有 daemon 就拉起一个，等它写好文件再连
    let ws_url = match super::process::resolve_ws_url().await {
        Ok(url) => url,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };

    // TUI 配色：主题是客户端自己的偏好（tui-state.json），不进 wem.json
    let tui_state = wem_tui::load_theme_preference();
    if !tui_state.is_empty() {
        wem_tui::ui::base::theme::set(wem_tui::ui::base::theme::Theme::from_name(&tui_state));
    }

    // WS 连 daemon（多端共享同一份 agent 状态；回环绑定即访问边界）
    let client: Arc<dyn DaemonApi> = match wem_tui::ws_client::AgentClient::connect(&ws_url).await {
        Ok(c) => Arc::new(c),
        Err(e) => {
            eprintln!("连 daemon 失败 ({ws_url}): {e}");
            std::process::exit(1);
        }
    };

    // 兼容判据只有协议版本：daemon 是常驻进程，改完代码不重启就会连上旧版。
    // 构建哈希只管「你跑的是哪一版」，两边重编时间不同不该拦住连接
    if let Ok(server_protocol) = client.server_protocol_version().await {
        if let Some(message) = protocol_mismatch(server_protocol) {
            eprintln!("{message}");
            std::process::exit(1);
        }
        // 构建不同只记一行：这只说明两边编译时间不同，不说明不兼容
        if let Ok(build) = client.server_version().await
            && build != wem_protocol::GIT_VERSION
        {
            eprintln!(
                "（提示）daemon 构建 {build}，客户端 {}：仅记录，不影响连接",
                wem_protocol::GIT_VERSION
            );
        }
    }

    // 默认模型：从 daemon 配置读（header / 欢迎卡 / /model 的显示源）
    let model = client
        .read_agent_settings()
        .await
        .ok()
        .and_then(|v| {
            v.get("default_model")
                .and_then(|m| m.as_str())
                .map(str::to_string)
        })
        .unwrap_or_default();

    // 进入终端 UI 主循环（阻塞直到用户退出）
    wem_tui::run(client, model, working_dir, trace_input).await?;
    Ok(())
}

/// 协议版本对不上就不许连：提示用户重启 daemon（它是常驻进程，编译完不重启
/// 就一直跑旧协议）。相同则返回 None——构建哈希不参与这个判定
fn protocol_mismatch(server_protocol: u32) -> Option<String> {
    let client_protocol = wem_protocol::wire::jsonrpc::PROTOCOL_VERSION;
    (server_protocol != client_protocol).then(|| {
        format!(
            "daemon 的协议版本 {server_protocol} 与客户端 {client_protocol} 不一致：\
             那是没重启的旧 daemon，请重启 daemon 后再连"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::protocol_mismatch;

    /// 协议版本相同、构建哈希不同 → 放行（前端重编不该拦住连接）
    #[test]
    fn the_same_protocol_version_is_compatible_whatever_the_build() {
        assert_eq!(
            protocol_mismatch(wem_protocol::wire::jsonrpc::PROTOCOL_VERSION),
            None
        );
    }

    /// 协议版本不同 → 拒绝，并提示重启 daemon
    #[test]
    fn a_different_protocol_version_is_refused_with_a_restart_hint() {
        let message = protocol_mismatch(wem_protocol::wire::jsonrpc::PROTOCOL_VERSION + 1)
            .expect("协议不一致必须拒绝");
        assert!(message.contains("重启"), "{message}");
    }
}
