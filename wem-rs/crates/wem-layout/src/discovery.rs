//! daemon 发现文件 — 这台机器上跑着的 daemon 是谁、在哪个端口
//!
//! 文件在数据根下（与 wem.db、logs/、sessions/ 同级），一份数据根只描述一个
//! daemon。daemon 开始监听后写它，正常退出时删掉；客户端连之前先读它，端口从
//! 这里来，不再靠约定猜。
//!
//! 崩溃残留（进程没了、文件还在）由客户端用「它记的端口还答不答健康检查」判定
//! 失效。端口才是真正的可用性判据：pid 活着而端口没人听，照样连不上。

use std::io;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use super::paths::data_root;

/// 发现文件名（数据根之下）
pub const DAEMON_FILE_NAME: &str = "daemon.json";

/// 一次 daemon 启动的自述。字段名就是桌面端 discovery.ts 读的那五个，
/// 改字段等于改协议：加字段要三端同时认，改名字没有兼容余地
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonRecord {
    pub pid: u32,
    /// 绑定的主机（回环地址）
    pub host: String,
    pub port: u16,
    /// 构建期注入的短哈希，与 /api/v1/health 回的是同一个：客户端据此判断
    /// 「这个端口上是不是我们这一版起的 daemon」
    pub version: String,
    /// 启动时刻（RFC3339）
    pub started_at: String,
}

impl DaemonRecord {
    /// 客户端连的地址
    pub fn ws_url(&self) -> String {
        crate::port::ws_url(&self.host, self.port)
    }
}

/// 发现文件的位置（数据根之下）
pub fn path() -> PathBuf {
    data_root().join(DAEMON_FILE_NAME)
}

/// 临时文件名的进程内序号：同进程两个写者各拿各的名字，不踩同一个临时文件。
/// 只单调加，不回绕（到 u64 上限之前早就不在这台机器上了）
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// 原子写：先写同目录临时文件，再 rename 盖过去。客户端任何时刻读到的要么是
/// 上一份完整的、要么是这一份完整的，不会撞上一个写了一半的 JSON。
///
/// 临时名带 pid 与进程内序号：固定名会被同进程的两个写者互踩（一个写进另一个的
/// 临时文件，改名时拿到半截内容）；pid 只隔开跨进程，计数隔开同进程。
///
/// Unix 下把权限收到 600：它是运行态文件，没有给同机其他用户看的理由。
/// Windows 没有这一位，权限跟着数据目录的 ACL 走（~/.wem 本来只有本人可读）。
pub fn write(path: &Path, record: &DaemonRecord) -> io::Result<()> {
    let body = serde_json::to_vec(record).map_err(io::Error::other)?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let temp = temp_path(path);
    if let Err(error) = write_temp(&temp, &body).and_then(|()| std::fs::rename(&temp, path)) {
        // 删不掉临时文件没有别的补救办法；原文件没被碰过，报出去的是失败本身
        let _ = std::fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

/// 同目录下这次写专用的临时文件名：原名 + pid + 进程内序号 + .tmp
fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| DAEMON_FILE_NAME.to_string());
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    path.with_file_name(format!("{name}.{}.{seq}.tmp", std::process::id()))
}

fn write_temp(temp: &Path, body: &[u8]) -> io::Result<()> {
    let mut file = std::fs::File::create(temp)?;
    // 先收权限再写内容：内容一刻都不以默认权限暴露
    restrict(&file)?;
    file.write_all(body)?;
    // 落盘之后再 rename：断电时不能出现「文件换名了、内容还在页缓存里」
    file.sync_all()
}

/// 读发现文件。不存在、读不出来、形状不对一律当「没有」——与指纹库同一条约定，
/// 客户端据此回落到探活，而不是拿着半份记录去连
pub fn read(path: &Path) -> Option<DaemonRecord> {
    let body = std::fs::read(path).ok()?;
    serde_json::from_slice(&body).ok()
}

/// 删发现文件（daemon 正常退出时）。本来就不在也算删掉了
pub fn remove(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

/// 权限收到「只有本人可读可写」。别的平台没有这一位，权限由目录 ACL 决定
#[cfg(unix)]
fn restrict(file: &std::fs::File) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict(_: &std::fs::File) -> io::Result<()> {
    Ok(())
}

// Tests

#[cfg(test)]
mod tests {
    use super::*;

    fn record(port: u16) -> DaemonRecord {
        DaemonRecord {
            pid: 4321,
            host: "127.0.0.1".into(),
            port,
            version: "1ca5543e".into(),
            started_at: "2026-01-02T03:04:05Z".into(),
        }
    }

    /// 写出去读得回来，且不留临时文件：rename 之后同目录只剩 daemon.json
    #[test]
    fn a_record_round_trips_through_an_atomic_write() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join(DAEMON_FILE_NAME);

        write(&path, &record(6810)).expect("写发现文件");

        assert_eq!(read(&path), Some(record(6810)));
        assert_eq!(
            only_file_in(dir.path()),
            DAEMON_FILE_NAME,
            "临时文件必须已经 rename 掉"
        );
    }

    /// 同进程两个线程同时写同一个发现文件：临时名带 pid + 序号，互不踩写；
    /// 最终读到的必须是其中一份完整记录，目录里也不留临时文件
    #[test]
    fn two_threads_writing_at_once_leave_one_whole_record() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join(DAEMON_FILE_NAME);

        let handles: Vec<_> = [record(7001), record(7002)]
            .into_iter()
            .map(|record| {
                let path = path.clone();
                std::thread::spawn(move || write(&path, &record))
            })
            .collect();
        for handle in handles {
            handle.join().expect("写线程不 panic").expect("写发现文件");
        }

        let got = read(&path).expect("最终是两份完整记录之一");
        assert!(got == record(7001) || got == record(7002), "{got:?}");
        assert_eq!(
            only_file_in(dir.path()),
            DAEMON_FILE_NAME,
            "临时文件都落位了，不留垃圾"
        );
    }

    /// 目录里唯一那个文件的名字
    fn only_file_in(dir: &Path) -> String {
        let names: Vec<String> = std::fs::read_dir(dir)
            .expect("读目录")
            .map(|entry| {
                entry
                    .expect("目录项")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(names.len(), 1, "目录里只该有一个文件: {names:?}");
        names.into_iter().next().unwrap()
    }

    /// 再启一次 daemon 覆盖上一份（新 pid、新端口）：读到的整份都是新的，
    /// 不会残留上一版字段
    #[test]
    fn a_second_write_replaces_the_whole_record() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join(DAEMON_FILE_NAME);

        write(&path, &record(6810)).expect("第一次写");
        write(&path, &record(6811)).expect("第二次写");

        assert_eq!(read(&path), Some(record(6811)));
    }

    /// 删掉之后就是「没有」；删一个本来就不在的文件不算失败（退出路径可能被
    /// 走两次：正常退出和信号兜底）
    #[test]
    fn removing_leaves_no_record_and_tolerates_a_missing_file() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join(DAEMON_FILE_NAME);

        remove(&path).expect("删不存在的文件不算失败");
        write(&path, &record(6810)).expect("写发现文件");
        remove(&path).expect("删掉");

        assert_eq!(read(&path), None);
    }

    /// 半份 JSON（上一版 daemon 正写到一半就崩了）当没有：客户端回落到探活，
    /// 而不是拿着缺字段的记录去连
    #[test]
    fn a_broken_file_reads_as_nothing() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join(DAEMON_FILE_NAME);

        std::fs::write(&path, b"{\"pid\":1,\"host\":").expect("写半份");
        assert_eq!(read(&path), None);

        std::fs::write(&path, b"{\"pid\":1}").expect("写缺字段的形状");
        assert_eq!(read(&path), None, "缺字段不是一份能用的记录");
    }

    /// 文件形状是跨端约定（桌面端 discovery.ts 按这五个键读）：键名逐个钉死
    #[test]
    fn the_file_holds_exactly_the_five_agreed_keys() {
        let value = serde_json::to_value(record(6810)).expect("序列化");
        let mut keys: Vec<&str> = value
            .as_object()
            .expect("记录是一个对象")
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            ["host", "pid", "port", "started_at", "version"],
            "字段名是桌面端 discovery.ts 的约定"
        );
    }

    /// 运行态文件只给自己看：Unix 上落盘就是 600
    #[cfg(unix)]
    #[test]
    fn the_file_is_readable_only_by_its_owner() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join(DAEMON_FILE_NAME);
        write(&path, &record(6810)).expect("写发现文件");

        let mode = std::fs::metadata(&path)
            .expect("读到元数据")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600, "运行态文件只给本人");
    }
}
