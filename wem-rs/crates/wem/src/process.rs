//! Daemon 进程管理：发现文件 → 探活 → 拉起，以及启动失败诊断。
//!
//! 连哪个 daemon 先看数据根下的发现文件（daemon.json）：它写下这次 daemon 的
//! 主机与端口，客户端不必猜。文件不在、或它记的端口已经没人应答时，回落到默认
//! 端口探活；那里也没人就拉起一个。

use std::path::Path;
use std::time::{Duration, Instant};

use wem_layout::discovery;

const HEALTH_TIMEOUT: Duration = Duration::from_secs(3);
const DAEMON_START_TIMEOUT: Duration = Duration::from_secs(10);
const READY_POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DaemonProbe {
    Running,
    NotListening,
    Unhealthy,
}

/// 探活结果决定接下来做什么
#[derive(Debug, PartialEq, Eq)]
enum Target {
    /// 发现文件在，它记的端口也答健康检查：连它写的那个地址
    Connect(String),
    /// 端口被占着却不答健康检查：残留句柄，拉起也是白拉
    Occupied { port: u16 },
    /// 没有 daemon：拉起一个
    Spawn,
}

async fn probe_daemon(port: u16) -> DaemonProbe {
    let Ok(result) = tokio::time::timeout(HEALTH_TIMEOUT, health_request(port)).await else {
        return DaemonProbe::Unhealthy;
    };
    result
}

async fn health_request(port: u16) -> DaemonProbe {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let mut stream = match tokio::net::TcpStream::connect(("127.0.0.1", port)).await {
        Ok(stream) => stream,
        Err(_) => return DaemonProbe::NotListening,
    };

    let request = format!(
        "GET /api/v1/health HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    if stream.write_all(request.as_bytes()).await.is_err() {
        return DaemonProbe::Unhealthy;
    }

    let mut response = Vec::new();
    if stream.read_to_end(&mut response).await.is_err() {
        return DaemonProbe::Unhealthy;
    }
    if is_health_response(&String::from_utf8_lossy(&response)) {
        DaemonProbe::Running
    } else {
        DaemonProbe::Unhealthy
    }
}

fn is_health_response(response: &str) -> bool {
    response.starts_with("HTTP/1.1 200") && response.contains("\"status\":\"ok\"")
}

fn unhealthy_port_error(port: u16) -> String {
    format!(
        "端口 127.0.0.1:{port} 已被占用，但健康检查失败；可能存在残留 daemon 或子进程。\
         请清理占用进程，或临时设置 WEM_PORT 使用其他端口"
    )
}

/// 连默认端口（发现文件不在或已失效时的回落地）
fn default_ws_url(port: u16) -> String {
    format!("ws://127.0.0.1:{port}/ws")
}

/// 决定连哪里：发现文件优先，其次按默认端口探活判断要不要拉起
async fn decide(record_path: &Path, default_port: u16) -> Target {
    if let Some(record) = discovery::read(record_path)
        && probe_daemon(record.port).await == DaemonProbe::Running
    {
        return Target::Connect(record.ws_url());
    }
    match probe_daemon(default_port).await {
        DaemonProbe::Running => Target::Connect(default_ws_url(default_port)),
        DaemonProbe::Unhealthy => Target::Occupied { port: default_port },
        DaemonProbe::NotListening => Target::Spawn,
    }
}

/// 这次连哪个地址：发现文件给的，没有就按默认端口探活；都没有就拉起一个再等它写好
pub async fn resolve_ws_url() -> Result<String, String> {
    let default_port = super::env::resolve_port();
    match decide(&discovery::path(), default_port).await {
        Target::Connect(url) => Ok(url),
        Target::Occupied { port } => Err(unhealthy_port_error(port)),
        Target::Spawn => spawn_daemon(default_port).await,
    }
}

/// 拉起 daemon，然后轮询等它写下发现文件——不以固定时长猜启动快慢。
///
/// 拉起时必须避免 daemon 继承客户端 stdin/stdout，并在 Windows 下使用独立控制台，
/// 防止后台服务的 Ctrl+C 处理影响终端客户端。
async fn spawn_daemon(port: u16) -> Result<String, String> {
    let exe = std::env::current_exe().map_err(|e| format!("找不到当前可执行文件: {e}"))?;
    let mut cmd = std::process::Command::new(&exe);
    cmd.args(["daemon", "--port", &port.to_string()])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|e| format!("拉起 daemon 失败 ({exe:?}): {e}"))?;
    let deadline = Instant::now() + DAEMON_START_TIMEOUT;
    let record_path = discovery::path();

    loop {
        // 只认这个 pid 写下的那份：上一个 daemon 崩掉留下的残骸立刻被判掉，
        // 不会拿着死进程的端口去连新起的这个
        if let Some(record) = discovery::read(&record_path)
            && record.pid == child.id()
        {
            return Ok(record.ws_url());
        }

        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!("daemon 启动后退出（{status}），端口 {port} 未就绪"));
        }

        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!(
                "daemon 启动超时（{:.0}s），端口 {port} 未就绪",
                DAEMON_START_TIMEOUT.as_secs_f64()
            ));
        }

        tokio::time::sleep(READY_POLL_INTERVAL).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use wem_layout::discovery::DaemonRecord;

    /// 一个只答健康检查的假 daemon，交回它的端口。探活判据挂在它上面
    async fn fake_daemon() -> u16 {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("临时端口");
        let port = listener.local_addr().expect("监听地址").port();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                // 先把请求读掉再关：带着未读数据关连接，对端收到的是 RST 而不是
                // FIN，客户端那边的 read 会失败
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await;
                let body = b"{\"status\":\"ok\",\"version\":\"test\"}";
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(body).await;
                let _ = stream.shutdown().await;
            }
        });
        port
    }

    /// 发现文件：写进临时目录，不碰真实数据根
    fn record_file(dir: &tempfile::TempDir, port: u16) -> std::path::PathBuf {
        let path = dir.path().join(discovery::DAEMON_FILE_NAME);
        discovery::write(
            &path,
            &DaemonRecord {
                pid: 4242,
                host: "127.0.0.1".into(),
                port,
                version: "test".into(),
                started_at: "2026-01-02T03:04:05Z".into(),
            },
        )
        .expect("写发现文件");
        path
    }

    /// 一个连着就没人听的端口：绑上再放掉，短期内没人抢
    async fn free_port() -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("临时端口");
        listener.local_addr().expect("监听地址").port()
    }

    /// 发现文件优先：它说哪个端口就连哪个，默认端口上有什么都不看
    #[tokio::test]
    async fn the_discovery_file_decides_where_to_connect() {
        let dir = tempfile::tempdir().unwrap();
        let port = fake_daemon().await;
        let path = record_file(&dir, port);
        let default_port = free_port().await;

        assert_eq!(
            decide(&path, default_port).await,
            Target::Connect(format!("ws://127.0.0.1:{port}/ws"))
        );
    }

    /// 没有发现文件（旧 daemon 留下的、或者被删了）就按默认端口探活：那儿有
    /// daemon 就照常连
    #[tokio::test]
    async fn a_missing_record_falls_back_to_the_default_port() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(discovery::DAEMON_FILE_NAME);
        let port = fake_daemon().await;

        assert_eq!(
            decide(&path, port).await,
            Target::Connect(default_ws_url(port))
        );
    }

    /// 崩溃残留（文件在、端口没人听）按失效处理：回落到默认端口，没人就拉起
    #[tokio::test]
    async fn a_stale_discovery_file_does_not_hide_a_dead_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let dead_port = free_port().await;
        let path = record_file(&dir, dead_port);
        let default_port = free_port().await;

        assert_eq!(decide(&path, default_port).await, Target::Spawn);
    }

    /// 端口被占着却不答健康检查：等满一个探测窗口就判「被占」，别去拉一个同样
    /// 绑不上的 daemon。时钟是虚拟的：探测窗口（3 秒）在运行时空闲时自动走完，
    /// 用例既不真等 3 秒，也不拿墙钟当判据——满载时真等会超过任何写死的上限
    #[tokio::test(start_paused = true)]
    async fn an_occupied_port_that_does_not_answer_health_fails_fast() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(discovery::DAEMON_FILE_NAME);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        // 模拟「端口可连接但健康检查无响应」的残留句柄
        tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            // 永不应答：连接挂到运行时关掉为止
            std::future::pending::<()>().await;
        });

        assert_eq!(decide(&path, port).await, Target::Occupied { port });
        assert!(unhealthy_port_error(port).contains("健康检查失败"));
    }

    #[test]
    fn accepts_exact_health_response() {
        assert!(is_health_response(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"status\":\"ok\",\"version\":\"1ca5543e\"}"
        ));
    }

    /// 端口上答 200 的别的东西（网页、别的服务）不算 daemon
    #[test]
    fn rejects_non_daemon_http_response() {
        assert!(!is_health_response(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n\r\n<html></html>"
        ));
    }

    /// 假 daemon 先跑一遍，确认探活判据本身没写反（其余用例都建在它上面）
    #[tokio::test]
    async fn the_fake_daemon_satisfies_the_probe() {
        let port = fake_daemon().await;
        assert_eq!(probe_daemon(port).await, DaemonProbe::Running);
    }
}
