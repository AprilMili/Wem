//! 内核不许依赖会话与应用层，也不许自己带 HTTP 客户端。
//!
//! 依赖只有一个方向：wem-agent（会话与应用层）→ wem-agent-core（领域与执行）。
//! 内核留的是模型要会什么的契约与模型事实；跟外面说话的实现（三家报文、HTTP
//! 客户端、SSE 拆帧）在 wem-provider，方向是 wem-provider → 本 crate。这条缝靠
//! 清单钉住——编译期看不见「反着引用」，只有这里会红。

fn manifest() -> String {
    std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"))
        .expect("core 的 Cargo.toml 必须可读")
}

/// 清单里声明了某个包没有：只认依赖行，注释行不算。按行首包名判，不按裸子串——
/// 包名 wem-agent-core 本身含 "wem-agent"
fn declares(manifest: &str, package: &str) -> bool {
    manifest.lines().any(|line| {
        let code = line.split('#').next().unwrap_or_default().trim();
        code.strip_prefix(package)
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_whitespace() || c == '='))
    })
}

#[test]
fn core_never_depends_on_the_session_layer() {
    let manifest = manifest();
    assert!(
        !declares(&manifest, "wem-agent"),
        "内核不许依赖会话与应用层：wem-agent-core 的 Cargo.toml 里出现了 wem-agent"
    );
    // 实现依赖契约，不是反过来
    assert!(
        !declares(&manifest, "wem-provider"),
        "内核不许依赖 provider 实现：wem-agent-core 的 Cargo.toml 里出现了 wem-provider"
    );
}

/// 跟外面说话的实现在 wem-provider：内核自己带 HTTP 客户端或 SSE 拆帧，就等于把
/// 基础设施搬进了内核
#[test]
fn core_carries_no_http_client_or_sse_framing() {
    let manifest = manifest();
    for package in ["reqwest", "eventsource-stream"] {
        assert!(
            !declares(&manifest, package),
            "HTTP 客户端与 SSE 拆帧在 wem-provider：wem-agent-core 的 Cargo.toml 里出现了 {package}"
        );
    }
}
