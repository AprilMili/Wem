//! axum 路由与应用装配：health、assets、/file、/ws 升级，外加 daemon 服务的启动与退休。

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use dashmap::DashMap;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use super::{AppError, WsSink, WsState, blocking, spawn_knowledge_broadcaster, ws_handler};
use crate::config::user_settings;
use crate::init::DaemonContext;
use crate::knowledge::Knowledge;
use crate::process::retirement::retirement_watchdog;
use wem_layout::discovery::{self, DaemonRecord};

/// 构建 Axum 应用（路由 + 状态）。connections 由 run_server 创建传入
/// （知识库变更广播 + ws_handler 共享）。
fn build_app(ctx: &DaemonContext, connections: Arc<DashMap<usize, WsSink>>) -> Router {
    spawn_knowledge_broadcaster(ctx.knowledge.clone(), connections.clone());

    let ws_routes = Router::new()
        .route(wem_layout::WS_PATH, get(ws_handler))
        .with_state(WsState {
            daemon: ctx.daemon_state.clone(),
            knowledge: ctx.knowledge.clone(),
            connections,
            next_conn_id: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            settings: user_settings::SettingsState {
                data_dir: std::path::PathBuf::from(&ctx.data_dir),
            },
        });

    let asset_routes = Router::new()
        .route("/assets/{workspace}/{doc_id}/{asset_id}", get(asset))
        .with_state(ctx.knowledge.clone());

    Router::new()
        .route("/api/v1/health", get(health))
        .route("/file", get(super::file::file))
        .merge(asset_routes)
        .merge(ws_routes)
        .layer(DefaultBodyLimit::max(10 * 1024 * 1024))
}

/// GET /api/v1/health — 健康检查（Electron main 探活用）。
///
/// `protocol_version` 是唯一能不能连的判据；`version` 只是构建标识（git 短哈希），
/// 供显示与排障——前端重编、daemon 没动时它照样变，那不影响兼容
async fn health() -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "status": "ok",
        "version": wem_protocol::GIT_VERSION,
        "protocol_version": wem_protocol::wire::jsonrpc::PROTOCOL_VERSION,
    }))
}

/// GET /assets/{workspace}/{doc_id}/{asset_id} — 一个工作空间里一篇文档的一份资源，按原始字节
/// 交回去，类型用资源自己的 MIME。工作空间、文档或资源找不到回 404，包打不开回 500。
///
/// 不占工作空间的锁：编辑器里每张图都来这里取一次，不该排在一个正在改文档的人后面。
async fn asset(
    State(knowledge): State<Arc<Knowledge>>,
    headers: HeaderMap,
    Path((workspace, doc_id, asset_id)): Path<(String, String, String)>,
) -> Response {
    let cors = match check_origin(&headers) {
        Ok(cors) => cors,
        Err(()) => return (StatusCode::FORBIDDEN, "origin not allowed").into_response(),
    };
    // 读资源是同步文件与 sqlite：挪到阻塞线程，不占 async worker
    let loaded = blocking(move || {
        knowledge
            .asset(&workspace, &doc_id, &asset_id)
            .map_err(AppError::from)
    })
    .await;
    let response = match loaded {
        Ok((mime, bytes)) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
        Err(AppError::NotFound(_)) => StatusCode::NOT_FOUND.into_response(),
        Err(other) => {
            tracing::warn!(%other, "读资源失败");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    };
    with_cors(response, cors)
}

/// HTTP 端点的来源闸门（/file 与 /assets 共用这一份）。
///
/// 不带 Origin 的请求放行、不加 CORS 头：`<img>`、`<iframe>` 导航和本机工具都不带它。
/// 带了 Origin 的只放行本机来源——回环 http(s)（Electron 开发期的 vite 源、纯浏览器
/// 调试）、file://（Electron 生产页）、null（file:// 页与沙箱 iframe 发 fetch 时的
/// 序列化形式）；外部网页发来的一律 403，挡的是拿用户的浏览器当跳板读本机文件。
///
/// 放行的回环 http(s) 来源交回 Some(origin)，由调用方回写 Access-Control-Allow-Origin
/// （开发期渲染页在 vite 端口、daemon 在另一个端口，跨源取字节要它）。null / file://
/// 不回写：Electron 的 file:// 页 fetch 回环不需要它，回写 null 反而让任意沙箱页都能读。
pub(super) fn check_origin(headers: &HeaderMap) -> Result<Option<String>, ()> {
    let Some(value) = headers.get(header::ORIGIN) else {
        return Ok(None);
    };
    let Ok(origin) = value.to_str() else {
        return Err(());
    };
    if origin == "null" {
        return Ok(None);
    }
    let Ok(url) = url::Url::parse(origin) else {
        return Err(());
    };
    if url.scheme() == "file" {
        return Ok(None);
    }
    if !matches!(url.scheme(), "http" | "https") {
        return Err(());
    }
    let loopback = match url.host() {
        Some(url::Host::Domain(host)) => host.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(host)) => host.is_loopback(),
        Some(url::Host::Ipv6(host)) => host.is_loopback(),
        _ => false,
    };
    if loopback {
        Ok(Some(origin.to_string()))
    } else {
        Err(())
    }
}

/// 放行的回环来源回写成 CORS 回应；没有来源（None）原样交回
pub(super) fn with_cors(mut response: Response, cors: Option<String>) -> Response {
    if let Some(origin) = cors
        && let Ok(value) = HeaderValue::from_str(&origin)
    {
        response
            .headers_mut()
            .insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
        response
            .headers_mut()
            .append(header::VARY, HeaderValue::from_static("Origin"));
    }
    response
}

/// 一个在服务的 daemon：绑到的地址、连接注册表与停机开关。
///
/// 常驻进程（`run_server`）与集成测试（`daemon_main::serve`）共用这一份装配；
/// 发现文件与退休看门狗属于常驻进程的生命周期，由拿到句柄的那一侧装
pub struct ServingDaemon {
    addr: SocketAddr,
    connections: Arc<DashMap<usize, WsSink>>,
    shutdown: CancellationToken,
    task: tokio::task::JoinHandle<Result<(), std::io::Error>>,
}

impl ServingDaemon {
    /// 实际绑上的地址（bind 传 :0 时端口由系统分配）
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    fn connections(&self) -> Arc<DashMap<usize, WsSink>> {
        self.connections.clone()
    }

    fn shutdown_token(&self) -> CancellationToken {
        self.shutdown.clone()
    }

    /// 停服务并等它收场
    pub async fn stop(self) -> Result<(), std::io::Error> {
        self.shutdown.cancel();
        self.finish().await
    }

    /// 等服务自己收场（退休看门狗触发，或监听出错）
    async fn wait(self) -> Result<(), std::io::Error> {
        self.finish().await
    }

    async fn finish(self) -> Result<(), std::io::Error> {
        self.task.await.unwrap_or_else(|error| {
            Err(std::io::Error::other(format!("服务任务异常退出: {error}")))
        })
    }
}

/// 在已绑定的监听上开始服务：新建连接注册表、装配应用、起 axum::serve。
pub(crate) async fn serve_bound(
    listener: TcpListener,
    ctx: DaemonContext,
) -> Result<ServingDaemon, std::io::Error> {
    let addr = listener.local_addr()?;
    // WS 连接注册表（知识库变更广播 + ws_handler 共享）
    let connections: Arc<DashMap<usize, WsSink>> = Arc::new(DashMap::new());
    let app = build_app(&ctx, connections.clone());
    let shutdown = CancellationToken::new();
    let signal = shutdown.clone();
    let task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async move { signal.cancelled().await })
            .await
    });
    Ok(ServingDaemon {
        addr,
        connections,
        shutdown,
        task,
    })
}

/// 启动 daemon 服务。生命周期由客户端驱动：无客户端连接且无活干连续
/// 宽限时长后优雅退出（见 retirement_watchdog），不独立存在
pub(crate) async fn run_server(addr: &str, ctx: DaemonContext) -> Result<(), std::io::Error> {
    let listener = TcpListener::bind(addr).await?;
    let sessions = ctx.daemon_state.session_manager.clone();
    let daemon = serve_bound(listener, ctx).await?;
    // 监听成功之后才写发现文件：客户端只该看见已经能连的 daemon。
    // 端口取实际绑上的那个（addr 里可能是 0，由系统分配）。这份东西活到这个函数
    // 结束——服务停了，Drop 把文件收走
    let _announcement = match DiscoveryFile::announce(discovery::path(), daemon.addr()) {
        Ok(file) => file,
        Err(error) => {
            // 发现文件写不下去就把刚起的服务停掉再报错：axum 不能留在后台没人管
            let _ = daemon.stop().await;
            return Err(error);
        }
    };
    println!("Wem daemon serving on {}", daemon.addr());

    tokio::spawn(retirement_watchdog(
        daemon.connections(),
        sessions,
        daemon.shutdown_token(),
    ));
    daemon.wait().await
}

/// 发现文件的生命周期：写成功就活到 Drop（正常退出即删）。
///
/// 崩溃时 Drop 不跑，文件留在盘上——客户端按「它记的端口还答不答健康检查」
/// 判定失效，不会拿着死进程的端口去连
struct DiscoveryFile {
    path: PathBuf,
}

impl DiscoveryFile {
    fn announce(path: PathBuf, local: SocketAddr) -> Result<Self, std::io::Error> {
        let started_at = time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .map_err(std::io::Error::other)?;
        // 绑 0.0.0.0 时对外仍是本机：记录一个客户端连得上的地址
        let host = if local.ip().is_unspecified() {
            std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
        } else {
            local.ip()
        };
        let record = DaemonRecord {
            pid: std::process::id(),
            host: host.to_string(),
            port: local.port(),
            version: wem_protocol::GIT_VERSION.to_string(),
            started_at,
        };
        discovery::write(&path, &record)?;
        Ok(Self { path })
    }
}

impl Drop for DiscoveryFile {
    fn drop(&mut self) {
        if let Err(error) = discovery::remove(&self.path) {
            // 删不掉只是留个残骸（客户端探活会判它失效），不该把退出搅黄
            tracing::warn!(path = %self.path.display(), %error, "删除发现文件失败");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一个建在临时目录里的知识库，那个目录自己就是一个工作空间，里面一篇文档带着一张图。
    /// 交回目录、知识库、工作空间的句柄、文档 ID 和资源 ID。先声明它、后声明目录的，
    /// 目录才能在监听停了之后删掉。
    async fn knowledge_with_asset() -> (tempfile::TempDir, Arc<Knowledge>, String, String, String) {
        let root = tempfile::tempdir().unwrap();
        let knowledge = Knowledge::load(&root.path().join("workspaces.json"));
        let workspace = knowledge.init(root.path()).unwrap();
        let created = knowledge
            .create_document(&workspace.id, "", "笔记")
            .unwrap();
        let doc_id = created.document.id.clone();
        let put = knowledge
            .put_asset(
                &workspace.id,
                &doc_id,
                None,
                b"\x89PNG\r\n\x1a\n\x00".to_vec(),
                None,
            )
            .unwrap();
        (root, knowledge, workspace.id, doc_id, put.asset_id)
    }

    #[tokio::test]
    async fn an_asset_is_served_with_its_mime_or_404() {
        let (_root, knowledge, workspace, doc_id, asset_id) = knowledge_with_asset().await;

        let response = asset(
            State(knowledge.clone()),
            HeaderMap::new(),
            Path((workspace.clone(), doc_id.clone(), asset_id.clone())),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/png",
            "没有给 MIME，类型从内容的头几个字节认出来"
        );
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        assert_eq!(bytes.as_ref(), b"\x89PNG\r\n\x1a\n\x00");

        let missing = asset(
            State(knowledge.clone()),
            HeaderMap::new(),
            Path((workspace.clone(), doc_id.clone(), "0".repeat(32))),
        )
        .await;
        assert_eq!(missing.status(), StatusCode::NOT_FOUND, "没有这个资源");
        let odd = asset(
            State(knowledge.clone()),
            HeaderMap::new(),
            Path((workspace, doc_id, "不是资源 ID".to_string())),
        )
        .await;
        assert_eq!(
            odd.status(),
            StatusCode::NOT_FOUND,
            "ID 的形状不对也是找不到"
        );
        let closed = asset(
            State(knowledge),
            HeaderMap::new(),
            Path(("s99".to_string(), "d".to_string(), "0".repeat(32))),
        )
        .await;
        assert_eq!(
            closed.status(),
            StatusCode::NOT_FOUND,
            "工作空间没有打开也是找不到"
        );
    }

    #[tokio::test]
    async fn an_asset_only_answers_loopback_or_local_origins() {
        let (_root, knowledge, workspace, doc_id, asset_id) = knowledge_with_asset().await;
        let route = (workspace, doc_id, asset_id);
        let origin = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::ORIGIN, HeaderValue::from_str(value).unwrap());
            headers
        };

        let local = asset(
            State(knowledge.clone()),
            origin("http://127.0.0.1:5173"),
            Path(route.clone()),
        )
        .await;
        assert_eq!(local.status(), StatusCode::OK, "回环来源放行");
        assert_eq!(
            local
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .unwrap(),
            "http://127.0.0.1:5173",
            "放行的回环来源回写 CORS 回应"
        );
        let desktop = asset(
            State(knowledge.clone()),
            origin("file://"),
            Path(route.clone()),
        )
        .await;
        assert_eq!(desktop.status(), StatusCode::OK, "Electron 生产页放行");
        assert_eq!(
            desktop.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN),
            None,
            "file:// 不回写 Access-Control-Allow-Origin"
        );
        let evil = asset(
            State(knowledge.clone()),
            origin("https://evil.example"),
            Path(route.clone()),
        )
        .await;
        assert_eq!(
            evil.status(),
            StatusCode::FORBIDDEN,
            "外部网页带 Origin 一律拒绝"
        );
        let opaque = asset(State(knowledge), origin("null"), Path(route)).await;
        assert_eq!(
            opaque.status(),
            StatusCode::OK,
            "null 来源放行但不回写 CORS 头"
        );
        assert_eq!(
            opaque.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN),
            None
        );
    }

    // ─── 发现文件 ──────────────────────────────────────────

    /// 发现文件：写下去的内容就是这次启动的自述，Drop（正常退出）后不留残骸
    #[tokio::test]
    async fn the_discovery_file_lives_until_the_server_lets_go() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join(wem_layout::discovery::DAEMON_FILE_NAME);

        let announcement = DiscoveryFile::announce(
            path.clone(),
            "127.0.0.1:6810".parse::<SocketAddr>().unwrap(),
        )
        .expect("写发现文件");

        let record = wem_layout::discovery::read(&path).expect("文件在盘上");
        assert_eq!(record.pid, std::process::id());
        assert_eq!(record.host, "127.0.0.1");
        assert_eq!(record.port, 6810);
        assert_eq!(record.version, wem_protocol::GIT_VERSION);
        assert!(
            record.started_at.ends_with('Z') && record.started_at.contains('T'),
            "启动时刻是 RFC3339: {}",
            record.started_at
        );

        drop(announcement);
        assert_eq!(
            wem_layout::discovery::read(&path),
            None,
            "正常退出要把它收走"
        );
    }
}
