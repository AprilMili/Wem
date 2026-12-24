//! 路径策略 — 统一决定配置和数据文件放哪里
//!
//! daemon 在整台电脑上只跑一个，但可能被 TUI 启动、被桌面端启动、也可能
//! 手动启动，每次的启动目录都可能不同。
//!
//! 开发 / 生产两套位置（is_dev 判定）：
//! - 开发模式（debug 编译，或设了 WEM_ENV=dev）：全部收在仓库根的
//!   .wem_develop/ 下（wem.json、wem.db、日志）——删掉整个文件夹即清空
//!   开发数据，不碰个人数据
//! - 生产模式（release 编译的安装版，或设了 WEM_ENV=prod）：数据放 ~/.wem/
//!   （全机一份）；配置先看当前目录有没有 wem.json（文件夹自己的配置优先），
//!   没有再用 ~/.wem/wem.json。~ 指用户主目录（Windows 是
//!   C:\Users\<用户名>\.wem\，代码里读 USERPROFILE）
//!
//! 环境变量（测试 / 特殊安装）：
//! - WEM_ENV：显式指定 dev / prod，盖过编译类型判定
//! - WEM_DATA_ROOT：数据根目录整个搬家（优先级最高）
//! - WEM_CONFIG：直接指定配置文件，跳过下面的查找

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// 配置文件名（各级查找共用）
pub const CONFIG_FILE_NAME: &str = "wem.json";

/// 开发 / 生产模式判定：WEM_ENV 显式指定优先；没设时看编译类型——
/// debug 编译（cargo run / cargo test / 桌面端开发模式跑的 target/debug exe）
/// 是开发模式，release（安装版）是生产模式
pub fn is_dev() -> bool {
    match std::env::var("WEM_ENV").as_deref() {
        Ok("dev") => true,
        Ok("prod") => false,
        _ => cfg!(debug_assertions),
    }
}

/// 数据根目录：WEM_DATA_ROOT 显式搬家 > 按模式（dev = 文件夹 .wem_develop/，
/// prod = ~/.wem/）。
///
/// 只算路径，不碰磁盘——问路径不该有副作用。建目录归 [`ensure_layout`]，
/// 进程启动处调一次
pub fn data_root() -> PathBuf {
    if let Ok(p) = std::env::var("WEM_DATA_ROOT")
        && !p.is_empty()
    {
        return PathBuf::from(p);
    }
    if is_dev() {
        return dev_data_root();
    }
    wem_home()
}

/// 开发模式的数据根：可执行文件所属文件夹（从 exe 往上找含 .git 的目录，
/// 即 git 仓库根）下的 .wem_develop/。不管从哪个目录启动（TUI 拉起 /
/// 手动跑 / 桌面端开发模式），exe 都编译自同一个仓库，所以数据始终落在
/// 文件夹的同一处；找不到 .git（exe 被拷走）就退回启动目录。
fn dev_data_root() -> PathBuf {
    let exe = std::env::current_exe().ok();
    dev_data_root_from(exe.as_deref())
}

/// dev_data_root 的纯计算部分：给定可执行文件路径算出它该用哪个数据根，
/// 不碰文件系统。单独拎出来是为了能在临时目录搭的假仓库上验查找链——
/// 直接测 dev_data_root 会去找本仓库旁边那个真实数据根。
fn dev_data_root_from(exe: Option<&Path>) -> PathBuf {
    let folder = exe
        .and_then(|exe| {
            exe.ancestors()
                .skip(1)
                // .git 是普通仓库是目录、worktree 是文件，两种都认
                .find(|d| d.join(".git").exists())
                .map(|d| d.to_path_buf())
        })
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    folder.join(".wem_develop")
}

/// 日志目录（data_root/logs）
pub fn log_dir() -> PathBuf {
    data_root().join("logs")
}

/// 默认 DB 路径（data_root/wem.db；wem.json 的 database.path 或 WEM_DB_PATH 可覆盖）
pub fn default_db_path() -> PathBuf {
    data_root().join("wem.db")
}

/// 全部 Session 的数据根目录。
pub fn sessions_root() -> PathBuf {
    data_root().join("sessions")
}

/// 单个 Session 的数据目录。
pub fn session_dir(session_id: &str) -> PathBuf {
    sessions_root().join(session_id)
}

/// 把请求路径按 `base` 解析成规范形态：相对路径按 `base` 补全，绝对路径原样；
/// 去掉 `\\?\` 长路径前缀，`.` 丢掉，`..` 与前一段抵消。纯词法，不碰文件系统
///（目标文件可能还不存在），也不判越界——越界判定在 contained_path；只要形态
/// 不判边界的调用方（权限判定记的事实时）直接用它。
///
/// 折叠之后拿去打开的路径里没有 `..`：内核不会再沿 `..` 穿过任何符号链接，
/// 符号链接指向哪里由调用方按真实位置另判（工具层在执行前展开，见
/// wem-agent 的 tools/shared/paths）
pub fn resolve_path(base: &Path, requested: &Path) -> PathBuf {
    let joined = if requested.is_absolute() {
        strip_verbatim(requested)
    } else {
        strip_verbatim(base).join(requested)
    };
    fold(&joined)
}

/// 把请求路径收进 `base` 之内：resolve_path 之后，结果必须以 `base` 为前缀。
/// `src/../a.rs` 这种折完还在目录里的路径照常通过；`../x` 与指向目录外的绝对
/// 路径都拒绝。
///
/// 这是越界的**第一道**（调用方入口处）；符号链接指向目录外的情形它看不见，
/// 调用方对已存在的目标 canonicalize 之后再判一次；权限引擎的路径规则是第三道
pub fn contained_path(base: &Path, requested: &Path) -> Result<PathBuf, String> {
    let base = strip_verbatim(base);
    let resolved = resolve_path(&base, requested);
    if !within(&base, &resolved) {
        return Err("路径在工作目录之外".to_string());
    }
    Ok(resolved)
}

/// 折叠 `.` 与 `..`。相对路径开头的 `.` 留着：它是「相对于基准」的标记，丢了
/// 就判不出还不在基准内；折不掉的 `..`（往上爬出了起点）原样留在开头，交给
/// 前缀判定去拒
fn fold(path: &Path) -> PathBuf {
    let mut prefix = PathBuf::new();
    let mut parts: Vec<OsString> = Vec::new();
    let mut leading_parents = 0usize;
    let mut leading_dot = false;
    for component in path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir => prefix.push(component.as_os_str()),
            Component::CurDir => {
                if prefix.as_os_str().is_empty() && parts.is_empty() && leading_parents == 0 {
                    leading_dot = true;
                }
            }
            Component::ParentDir => {
                // 有根的路径，根上的 `..` 留在根（/../etc 与 /etc 同一处；Windows 的
                // \..\etc 同理，它没有盘符前缀，is_absolute 是 false 但有根）
                if parts.pop().is_none() && !path.has_root() {
                    leading_parents += 1;
                    leading_dot = false;
                }
            }
            Component::Normal(part) => parts.push(part.to_os_string()),
        }
    }
    let mut out = prefix;
    for _ in 0..leading_parents {
        out.push("..");
    }
    if leading_dot {
        out.push(".");
    }
    for part in parts {
        out.push(part);
    }
    out
}

/// 前缀判定按平台语义：Windows 的路径不区分大小写，而字符串前缀比较是敏感的
/// （客户端给小写盘符就会把合法路径判成越界）
fn within(base: &std::path::Path, joined: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        let base_parts: Vec<_> = base.components().collect();
        let joined_parts: Vec<_> = joined.components().collect();
        base_parts.len() <= joined_parts.len()
            && base_parts.iter().zip(&joined_parts).all(|(a, b)| {
                a.as_os_str()
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())
            })
    }
    #[cfg(not(windows))]
    {
        joined.starts_with(base)
    }
}

/// 去掉 Windows 的长路径 / 设备前缀（`\\?\`、`\\.\`）：它不是路径的一部分，
/// 只是 canonicalize 的一种写法。权限规则按普通绝对路径匹配，带前缀的路径
/// 到了引擎那里一条规则都对不上
///
/// `\\?\UNC\server\share\...` 是长路径写法的 UNC：摘掉前缀后不是「盘符」而是一个
/// 裸 `UNC\`，所以单独认出来还原成普通 `\\server\share\...`
pub fn strip_verbatim(path: &Path) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{rest}"));
    }
    match text
        .strip_prefix(r"\\?\")
        .or_else(|| text.strip_prefix(r"\\.\"))
    {
        Some(rest) => PathBuf::from(rest),
        None => path.to_path_buf(),
    }
}

/// 生产目录骨架：首次运行把东西该在的地方一次建好，用户「文件都在哪」有答案。
///
/// 布局（data_root 之下）：
/// - wem.json 配置；wem.db 数据库；logs/ 日志；sessions/ 会话附件与快照；
/// - models/asr/ 本地语音模型（用户手动放置，见 audio/local.rs 的约定）。
/// 失败一律上报（`?`）：建不出来就该在启动时停下，而不是运行期某次写盘才发现
pub fn ensure_layout() -> std::io::Result<PathBuf> {
    let root = data_root();
    std::fs::create_dir_all(&root)?;
    std::fs::create_dir_all(sessions_root())?;
    std::fs::create_dir_all(log_dir())?;
    std::fs::create_dir_all(root.join("models").join("asr"))?;
    Ok(root)
}

/// 找配置文件的位置：
/// 1. 设了 WEM_CONFIG 环境变量 → 直接用它
/// 2. 开发模式 → .wem_develop/wem.json（开发配置和数据放一起）
/// 3. 生产模式：当前目录有 wem.json 就用它（文件夹自己的配置优先），
///    没有再用 ~/.wem/wem.json（个人默认配置）
pub fn config_path() -> PathBuf {
    if let Ok(p) = std::env::var("WEM_CONFIG")
        && !p.is_empty()
    {
        return PathBuf::from(p);
    }
    if is_dev() {
        return data_root().join(CONFIG_FILE_NAME);
    }
    let local = Path::new(CONFIG_FILE_NAME);
    if local.exists() {
        return local.to_path_buf();
    }
    data_root().join(CONFIG_FILE_NAME)
}

// ─── wem 的家目录 ─────────────────────────────────────────────

/// wem 全局配置目录（~/.wem；多端一致的 USERPROFILE/HOME 解析）
pub fn wem_home() -> PathBuf {
    home_dir().join(".wem")
}

/// 用户主目录。两个环境变量都没有（服务环境里跑）时退回当前目录，
/// 和开发模式找不到 .git 时退回启动目录同一个道理
fn home_dir() -> PathBuf {
    std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::current_dir().unwrap_or_default())
}

/// 全局助手的默认工作区（~/.wem/workspace；相对路径的草稿/临时产物落点，
/// 也是它的文件工具的边界：模型给的路径越出它就被拒，与文件夹会话同一条规矩）
pub fn assistant_working_dir() -> PathBuf {
    wem_home().join("workspace")
}

// Tests

#[cfg(test)]
mod tests {
    use super::*;

    /// 环境变量是进程级的，而 cargo 默认并行跑测试——下面几个用例操作
    /// 同一批变量（WEM_CONFIG / WEM_ENV / WEM_DATA_ROOT / USERPROFILE），并行
    /// 会互相打乱断言（一个刚 set、另一个就清掉）。用一把进程内锁把它们串行化
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn lock_env() -> std::sync::MutexGuard<'static, ()> {
        ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 查找链：WEM_CONFIG 显式指定直接命中（其余分支在 data_root_* 用例
    /// 一并覆盖）
    #[test]
    fn config_path_respects_env_override() {
        let _guard = lock_env();
        // SAFETY: ENV_LOCK 保证与同类测试串行，进程内独占修改
        unsafe { std::env::set_var("WEM_CONFIG", "/tmp/zz-wem.json") };
        assert_eq!(config_path(), PathBuf::from("/tmp/zz-wem.json"));
        unsafe { std::env::remove_var("WEM_CONFIG") };
    }

    /// 开发数据根就是 exe 往上第一个含 .git 的目录下的 .wem_develop/。
    /// 用临时目录搭一棵假的仓库树来验查找链：断言真实数据根长在哪，就会去
    /// 碰本仓库旁边那个 .wem_develop
    #[test]
    fn dev_data_root_sits_below_the_git_root() {
        let repo = tempfile::tempdir().expect("系统临时目录不可用");
        std::fs::create_dir(repo.path().join(".git")).expect(".git 可建");
        let exe = repo
            .path()
            .join("target")
            .join("debug")
            .join("deps")
            .join("wem.exe");
        std::fs::create_dir_all(exe.parent().expect("exe 有父目录")).expect("目录可建");

        assert_eq!(
            dev_data_root_from(Some(&exe)),
            repo.path().join(".wem_develop")
        );
    }

    /// 一路往上都没有 .git（exe 被拷走）：退回启动目录
    #[test]
    fn dev_data_root_falls_back_to_the_launch_dir() {
        let cwd = std::env::current_dir().expect("当前目录可读");
        assert_eq!(dev_data_root_from(None), cwd.join(".wem_develop"));
    }

    /// 生产模式：数据根是用户主目录下的 .wem/。USERPROFILE 指向临时目录，
    /// 不碰真实家目录
    #[test]
    fn data_root_is_the_home_wem_dir_in_prod() {
        let _guard = lock_env();
        let home = tempfile::tempdir().expect("系统临时目录不可用");
        let previous_home = std::env::var_os("USERPROFILE");
        // SAFETY: ENV_LOCK 保证与同类测试串行，进程内独占修改
        unsafe {
            std::env::remove_var("WEM_DATA_ROOT");
            std::env::set_var("WEM_ENV", "prod");
            std::env::set_var("USERPROFILE", home.path());
        }
        let root = data_root();
        assert_eq!(root, home.path().join(".wem"));
        // 只算路径：目录由 ensure_layout 建（启动处调一次），问路径不碰磁盘
        assert!(!root.exists(), "data_root 不该顺手建目录");
        // SAFETY: 同上
        unsafe {
            std::env::remove_var("WEM_ENV");
            match previous_home {
                Some(home) => std::env::set_var("USERPROFILE", home),
                None => std::env::remove_var("USERPROFILE"),
            }
        }
    }

    /// WEM_DATA_ROOT 覆盖一切：连生产模式都盖掉
    #[test]
    fn data_root_follows_the_explicit_override() {
        let _guard = lock_env();
        let tmp = tempfile::tempdir().expect("系统临时目录不可用");
        let tmp_root = tmp.path().to_path_buf();
        // SAFETY: ENV_LOCK 保证与同类测试串行，进程内独占修改
        unsafe {
            std::env::set_var("WEM_ENV", "prod");
            std::env::set_var("WEM_DATA_ROOT", &tmp_root);
        }
        assert_eq!(data_root(), tmp_root);
        // SAFETY: 同上
        unsafe {
            std::env::remove_var("WEM_DATA_ROOT");
            std::env::remove_var("WEM_ENV");
        }
    }

    /// 首次运行把目录骨架建好：会话、日志、本地模型目录都在数据根下
    #[test]
    fn ensure_layout_creates_the_skeleton() {
        let _guard = lock_env();
        let tmp = tempfile::tempdir().expect("系统临时目录不可用");
        let tmp_root = tmp.path().to_path_buf();
        // SAFETY: ENV_LOCK 保证与同类测试串行
        unsafe { std::env::set_var("WEM_DATA_ROOT", &tmp_root) };
        let root = ensure_layout().expect("骨架应建成功");
        assert_eq!(root, tmp_root);
        for dir in ["sessions", "logs", "models/asr"] {
            assert!(tmp_root.join(dir).is_dir(), "{dir} 应被创建");
        }
        // SAFETY: 同上
        unsafe { std::env::remove_var("WEM_DATA_ROOT") };
    }

    /// 越界判定：爬出目录的 `..` 与落在工作目录之外的绝对路径都要拒绝，目录内原样通过
    #[test]
    fn contained_path_rejects_parent_dir_and_outside_absolute_paths() {
        let base = std::path::Path::new("/work/session");
        assert!(contained_path(base, std::path::Path::new("a/b")).is_ok());
        assert!(
            contained_path(base, std::path::Path::new("../escape")).is_err(),
            "爬出目录的 .. 必须拒"
        );
        assert!(
            contained_path(base, std::path::Path::new("/etc/passwd")).is_err(),
            "工作目录之外的绝对路径必须拒"
        );
        assert!(
            contained_path(base, std::path::Path::new("/work/session/x")).is_ok(),
            "目录内的绝对路径照常通过"
        );
        assert!(
            contained_path(base, std::path::Path::new("a/../../escape")).is_err(),
            "先下再上、净效果爬出目录的也要拒"
        );
    }

    /// `..` 折叠而不是一律拒：折完还在目录里的（src/../a.rs）通过并交回折叠后的
    /// 形态——拿去打开的路径里没有 `..`，符号链接穿不过去
    #[test]
    fn parent_dirs_are_folded_when_they_stay_inside() {
        let base = std::path::Path::new("/work/session");
        assert_eq!(
            resolve_path(base, std::path::Path::new("src/../a.rs")),
            PathBuf::from("/work/session/a.rs")
        );
        assert_eq!(
            resolve_path(base, std::path::Path::new("./src/./b/../c.rs")),
            PathBuf::from("/work/session/src/c.rs")
        );
        assert_eq!(
            resolve_path(base, std::path::Path::new("src")),
            PathBuf::from("/work/session/src"),
            "目录内的 .. 折叠后通过"
        );
        // 绝对路径根上的 .. 留在根：/../etc 与 /etc 同一处，不会拼出 ../etc 这种怪形态
        assert_eq!(
            resolve_path(base, std::path::Path::new("/../etc")),
            PathBuf::from("/etc")
        );
        // 相对基准 + 爬出起点的 ..：折不掉的 .. 留在开头，前缀判定据此拒
        assert_eq!(
            resolve_path(Path::new("."), Path::new("../x")),
            PathBuf::from("../x")
        );
        assert_eq!(
            resolve_path(Path::new("."), Path::new("../..")),
            PathBuf::from("../.."),
            "两层 .. 不能折成一层"
        );
        assert_eq!(
            resolve_path(Path::new("."), Path::new("a.rs")),
            PathBuf::from("./a.rs"),
            "相对基准开头的 . 留着，不然判不出还在基准内"
        );
        assert!(contained_path(Path::new("."), Path::new("a.rs")).is_ok());
        assert!(contained_path(Path::new("."), Path::new("../a.rs")).is_err());
    }

    /// 同一个目录的几种写法都算在目录内：带 `\\?\` 长路径前缀、尾部多一个分隔符；
    /// 输出不带前缀
    #[test]
    fn contained_path_normalizes_the_shapes_of_the_same_directory() {
        let base = std::path::Path::new(r"L:\CCSpace\Wem");

        let long = contained_path(base, std::path::Path::new(r"\\?\L:\CCSpace\Wem\src\a.rs"))
            .expect("带长路径前缀的目录内路径");
        assert!(
            !long.to_string_lossy().starts_with(r"\\?\"),
            "输出不带 \\\\?\\\\: {}",
            long.display()
        );

        // 根部带 `\\?\`、请求是相对路径：也要认得出
        let from_long_base = contained_path(
            std::path::Path::new(r"\\?\L:\CCSpace\Wem"),
            std::path::Path::new("src"),
        )
        .expect("根带前缀、请求是相对路径");
        assert!(!from_long_base.to_string_lossy().starts_with(r"\\?\"));

        // 尾部多一个分隔符
        assert!(
            contained_path(
                std::path::Path::new(r"L:\CCSpace\Wem\"),
                std::path::Path::new("src")
            )
            .is_ok(),
            "尾部斜杠不是另一个目录"
        );

        // 折完还在目录内的 .. 通过，并交回折叠后的形态
        assert_eq!(
            contained_path(base, std::path::Path::new("src/../a.rs")),
            Ok(PathBuf::from(r"L:\CCSpace\Wem\a.rs"))
        );
    }

    /// Windows 上路径不区分大小写：客户端给小写盘符 / 小写目录名，仍是同一个目录
    #[test]
    fn contained_path_compares_case_insensitively_on_windows() {
        let base = std::path::Path::new(r"L:\CCSpace\Wem");
        let lower = std::path::Path::new(r"l:\ccspace\wem\src\a.rs");

        assert_eq!(
            contained_path(base, lower).is_ok(),
            cfg!(windows),
            "Windows 上大小写不同仍是目录内；别的平台 `l:\\...` 本就不是绝对路径"
        );
    }

    /// 前缀去掉之后不留 `\\?\`：UNC 长路径还原成 `\\server\share\...`，不是相对路径
    /// `UNC\server\share\...`；盘符与设备路径的旧行为不变
    #[test]
    fn strip_verbatim_restores_unc_paths() {
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\UNC\server\share\dir\a.rs")),
            PathBuf::from(r"\\server\share\dir\a.rs")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"\\?\L:\CCSpace\Wem\a.rs")),
            PathBuf::from(r"L:\CCSpace\Wem\a.rs")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"\\.\pipe\wem")),
            PathBuf::from(r"pipe\wem")
        );
        assert_eq!(
            strip_verbatim(Path::new(r"L:\CCSpace\Wem")),
            PathBuf::from(r"L:\CCSpace\Wem"),
            "没有前缀的原样交回"
        );
    }

    /// UNC 共享根的越界判定与盘符路径同一套：分量逐个比，服务器名与共享名也折叠大小写
    #[cfg(windows)]
    #[test]
    fn unc_containment_folds_case_like_drive_paths() {
        let base = Path::new(r"\\Server\Share\proj");
        assert_eq!(
            contained_path(base, Path::new(r"\\server\share\proj\src\a.rs")),
            Ok(PathBuf::from(r"\\server\share\proj\src\a.rs")),
            "大小写不同仍是同一处，交回的是折叠后的原写法"
        );
        assert!(
            contained_path(base, Path::new(r"\\server\share\other\a.rs")).is_err(),
            "别的共享名在外面"
        );
    }
}
