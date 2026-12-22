//! 运行参数解析：连接端口、协议兼容判据、工作目录、输入追踪开关
//!
//! 客户端只管连接参数：端口由 WEM_PORT 或协议默认值定，工作目录由 -C/--cd
//! 或当前目录定，协议版本对不上就不连。读 wem.json（providers/hooks）是 daemon 的事。

use std::path::PathBuf;

use wem_tui::daemon_api::DaemonApi;

/// 连接端口：WEM_PORT 覆盖，否则协议默认值。
pub fn resolve_port() -> u16 {
    std::env::var("WEM_PORT")
        .ok()
        .and_then(|p| p.parse::<u16>().ok())
        .unwrap_or_else(wem_layout::default_port)
}

/// 工作目录：-C/--cd 指定（相对路径以 current_dir 解析），缺省 current_dir。
/// 统一 canonicalize + 去 Windows UNC 前缀——保证与 DB 的 folder 字符串可比。
/// 指定的目录不存在是调用方的错，按错误交回而不是在这里退出进程
pub fn resolve_working_dir(cd: Option<PathBuf>) -> Result<PathBuf, Box<dyn std::error::Error>> {
    match cd {
        Some(p) => {
            let abs = if p.is_absolute() {
                p
            } else {
                std::env::current_dir()?.join(p)
            };
            if !abs.is_dir() {
                return Err(format!("工作目录不存在: {}", abs.display()).into());
            }
            Ok(wem_layout::normalize_folder(&abs))
        }
        // 缺省也走同一次规范化：两端（客户端 / 会话归属过滤）必须落到同一个字符串
        None => Ok(wem_layout::normalize_folder(&std::env::current_dir()?)),
    }
}

/// 输入延迟追踪的开合：命令行开关与环境变量等价，且不改进程环境。
/// 调试构建默认开着（要关就写 WEM_TUI_TRACE_INPUT=0）：性能问题第一步是先有数据
pub fn resolve_trace_input(flag: bool) -> bool {
    flag || match std::env::var("WEM_TUI_TRACE_INPUT") {
        Ok(value) => value == "1",
        Err(_) => cfg!(debug_assertions),
    }
}

/// 协议版本对不上就不许连：提示用户重启 daemon（它是常驻进程，编译完不重启
/// 就一直跑旧协议）。相同则返回 None——构建哈希不参与这个判定
pub fn protocol_mismatch(server_protocol: u32) -> Option<String> {
    let client_protocol = wem_protocol::wire::jsonrpc::PROTOCOL_VERSION;
    (server_protocol != client_protocol).then(|| {
        format!(
            "daemon 的协议版本 {server_protocol} 与客户端 {client_protocol} 不一致：\
             那是没重启的旧 daemon，请重启 daemon 后再连"
        )
    })
}

/// 连上 daemon 之后的兼容闸门：协议版本不一致交回提示（不许连），一致但两边构建
/// 不同交回一行说明（不影响连接）。两个客户端模式共用这一条判据；版本号问不到就
/// 不拦，后续 RPC 自己会报
pub async fn server_notice(client: &dyn DaemonApi) -> Result<Option<String>, String> {
    let Ok(server_protocol) = client.server_protocol_version().await else {
        return Ok(None);
    };
    if let Some(message) = protocol_mismatch(server_protocol) {
        return Err(message);
    }
    match client.server_version().await {
        Ok(build) if build != wem_protocol::GIT_VERSION => Ok(Some(format!(
            "（提示）daemon 构建 {build}，客户端 {}：仅记录，不影响连接",
            wem_protocol::GIT_VERSION
        ))),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::protocol_mismatch;

    /// 协议版本相同 → 放行
    #[test]
    fn the_same_protocol_version_is_compatible() {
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
