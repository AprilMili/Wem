//! 一条 WS 连接的接收半边：握手闸门、Origin 校验、读写循环。
//!
//! 写半边在 stream（有界队列 + 独占 socket 的 writer 任务）：每条连接只有一个
//! writer 握着真实 socket，别的任务只往队列里投递。

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use dashmap::DashMap;
use futures::stream::{Stream, StreamExt};
use tokio_util::sync::CancellationToken;

use wem_protocol::wire::jsonrpc::{Id, Request, Response};

use super::reply;
use super::stream::{self, ConnectionSubscriptions, WsSink};
use crate::DaemonState;
use crate::api::dispatch;
use crate::knowledge::Knowledge;

/// /ws 共享状态：内核 + 知识库 + 活跃连接注册表（每连接一个发送端）
#[derive(Clone)]
pub(crate) struct WsState {
    pub daemon: Arc<DaemonState>,
    /// 知识库：一个工作空间和盯着它的监听，文档从这里读写
    pub knowledge: Arc<Knowledge>,
    pub connections: Arc<DashMap<usize, WsSink>>,
    pub next_conn_id: Arc<AtomicUsize>,
    /// 用户设置持久化（settings.get/set RPC；settings.json 在数据目录）
    pub settings: crate::config::user_settings::SettingsState,
}

/// 一条连接的私有部分：往哪写、握着哪些订阅、什么时候停。
/// 路由表把它交给需要它的处理函数（订阅要加转发任务，session.send 要回发起方）。
pub(crate) struct Connection {
    pub(crate) sink: WsSink,
    pub(crate) subscriptions: ConnectionSubscriptions,
    pub(crate) closed: CancellationToken,
}

/// /ws 入口。daemon 只监听 127.0.0.1——回环绑定是访问边界；另校验 Origin：
/// 浏览器发出的握手带自己的 Origin，页面脚本不能把它改成任意值，只允许本机来源；
/// 无 Origin 的 TUI / VSCode 扩展宿主等本机 Node 客户端放行。Electron 生产页
/// 由主进程把固定 /ws 的握手规范化成回环 HTTP 后再交给这里校验。
/// 挡的是「本机恶意网页连回环端口借 agent 执行命令」——WebSocket 不受同源限制
pub(crate) async fn ws_handler(
    ws: WebSocketUpgrade,
    headers: axum::http::HeaderMap,
    State(state): State<WsState>,
) -> axum::response::Response {
    if let Some(value) = headers.get(axum::http::header::ORIGIN) {
        let origin = value.to_str().unwrap_or("<invalid>");
        if value.to_str().is_err() || !origin_allowed(origin) {
            tracing::warn!(%origin, "WS 握手被拒：非本机来源");
            return axum::response::Response::builder()
                .status(axum::http::StatusCode::FORBIDDEN)
                .body(axum::body::Body::from("origin not allowed"))
                .unwrap_or_else(|_| axum::response::Response::new(axum::body::Body::empty()));
        }
    }
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

/// 允许的浏览器来源：仅结构化为回环 host 的 http(s)。
/// Electron 生产页的 file:// 由主进程规范化；VSCode webview 不直连 daemon。
fn origin_allowed(origin: &str) -> bool {
    let Ok(url) = url::Url::parse(origin) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(host)) => host.is_loopback(),
        Some(url::Host::Ipv6(host)) => host.is_loopback(),
        _ => false,
    }
}

/// 连接的生命周期：开出发送队列、进注册表、按条读、断开后收拾。
/// 每个 Session/Agent 只有在客户端显式订阅后才建立转发任务。
async fn handle_socket(socket: WebSocket, state: WsState) {
    let (socket_writer, incoming) = socket.split();
    let closed = CancellationToken::new();
    let sink = stream::start_writer(socket_writer, closed.clone());
    let conn_id = state.next_conn_id.fetch_add(1, Ordering::Relaxed);
    state.connections.insert(conn_id, sink.clone());
    let conn = Connection {
        sink,
        subscriptions: ConnectionSubscriptions::new(),
        closed: closed.clone(),
    };

    read_loop(incoming, &state, &conn).await;
    closed.cancel();
    state.connections.remove(&conn_id);
}

/// 按条读请求，直到对端断开或这条连接的写端死了。
///
/// 写失败时 writer 任务会取消 closed：此时回包已经没有出口，读循环却还等在对端
/// 的下一条上——连接一直挂在注册表里，退休看门狗会以为还有客户端连着。所以
/// 等下一条要和 closed 一起等
async fn read_loop<S>(mut incoming: S, state: &WsState, conn: &Connection)
where
    S: Stream<Item = Result<Message, axum::Error>> + Unpin,
{
    loop {
        let next = tokio::select! {
            biased;
            _ = conn.closed.cancelled() => break,
            next = incoming.next() => next,
        };
        match next {
            Some(Ok(Message::Text(t))) => handle_text(&t, state, conn).await,
            Some(Ok(Message::Close(_))) | Some(Err(_)) | None => break,
            Some(Ok(_)) => continue,
        }
    }
}

/// 一条文本消息：解析成 JSON-RPC 请求，按方法名进路由表，应答投回发送队列。
async fn handle_text(text: &str, state: &WsState, conn: &Connection) {
    let request: Request = match serde_json::from_str(text) {
        Ok(request) => request,
        Err(error) => {
            reply::send(
                &conn.sink,
                Response::error(
                    Id::Null,
                    wem_protocol::wire::jsonrpc::PARSE_ERROR,
                    format!("JSON 解析失败: {error}"),
                ),
            )
            .await;
            return;
        }
    };
    if let Some(response) = dispatch(request, state, conn).await {
        reply::send(&conn.sink, response).await;
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use futures::stream;
    use serde_json::json;

    use super::{Message, origin_allowed, read_loop};
    use crate::tests::{connection, ws_state};
    /// Origin 只放行结构化解析后的回环 http(s) host。
    #[test]
    fn origin_gate() {
        assert!(origin_allowed("http://localhost:5173"));
        assert!(origin_allowed("http://127.0.0.1:8080"));
        assert!(origin_allowed("https://[::1]:6809"));
        assert!(origin_allowed("http://127.0.0.2:6809"));
        assert!(!origin_allowed("file://"));
        assert!(!origin_allowed("vscode-webview://abc"));
        assert!(!origin_allowed("https://localhost.evil.com"));
        assert!(!origin_allowed("https://evil.com"));
        assert!(!origin_allowed("http://192.168.1.10:6809"));
    }

    /// 一条文本请求经读循环进路由表，回答投回这条连接的发送队列
    #[tokio::test]
    async fn a_text_request_is_routed_and_its_answer_lands_on_the_outbox() {
        let home = tempfile::tempdir().unwrap();
        let state = ws_state(home.path());
        let (conn, mut outbox) = connection();
        let request = json!({
            "jsonrpc": "2.0", "id": 7, "method": "server.info", "params": {}
        })
        .to_string();
        let frames = stream::iter(vec![Ok(Message::Text(request.into()))]);

        // 流只有这一帧：读完遇到 None 就收场
        read_loop(frames, &state, &conn).await;

        let frame = outbox.recv().await.expect("应答应进发送队列");
        let Message::Text(text) = frame else {
            panic!("应为文本帧");
        };
        let value: serde_json::Value = serde_json::from_str(text.as_str()).expect("JSON 帧");
        assert_eq!(value["id"], 7);
        assert_eq!(value["result"]["version"], wem_protocol::GIT_VERSION);
    }

    /// 写端死了（closed 被取消）读循环就退，不再等对端的下一条：
    /// 否则连接一直挂在注册表里，退休看门狗以为还有客户端连着
    #[tokio::test]
    async fn the_read_loop_exits_when_the_writer_dies() {
        let home = tempfile::tempdir().unwrap();
        let state = ws_state(home.path());
        let (conn, _outbox) = connection();
        let closed = conn.closed.clone();
        let reading = tokio::spawn(async move {
            read_loop(
                stream::pending::<Result<Message, axum::Error>>(),
                &state,
                &conn,
            )
            .await;
        });

        closed.cancel();
        tokio::time::timeout(Duration::from_secs(2), reading)
            .await
            .expect("写端死后读循环不该还等在对端的下一条上")
            .expect("任务不 panic");
    }
}
