//! 危险路径保护 — bypass-immune 核心
//!
//! 照搬 Claude Code filesystem.ts。所有检查对 Bypass 模式免疫：
//! 无论什么规则状态，命中危险路径仍由调用方返回 Ask。
//!
//! 防御层次（检查顺序对应 checkPathSafetyForAutoEdit）：
//! 1. Windows 可疑模式（UNC / 长前缀 / ADS / 8.3 短名 / 尾点尾空格 / DOS 设备 / 三点）
//! 2. 危险目录段（跨产品的 .git / .vscode / .idea / .ssh…，加上装配时交给引擎的
//!    产品目录名，如 .wem）
//! 3. 危险文件名（shell rc / .gitconfig / .mcp.json，加上装配时交给引擎的产品配置文件名）
//!
//! 不变量：所有路径比较前大小写归一化（防 .WEM/.Git 绕过 macOS/Windows
//! 大小写不敏感 FS）；同时检查原始路径与 canonicalize 解析路径（防 symlink 绕过）。

use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use regex::Regex;

/// 危险文件 — 可用于代码执行或数据外泄，bypass-immune。
/// 只列跨产品通用的；产品自己的配置文件（含密钥那类）由装配时交给引擎
///（PermissionEngine 的 sensitive_files），内核不认识配置文件叫什么
pub const DANGEROUS_FILES: &[&str] = &[
    ".gitconfig",
    ".gitmodules",
    ".bashrc",
    ".bash_profile",
    ".zshrc",
    ".zprofile",
    ".profile",
    ".ripgreprc",
    ".mcp.json",
    // 凭据类（3.2：密钥进上下文会随会话落盘）
    ".netrc",
    ".npmrc",
    ".pypirc",
    ".envrc",
];

/// 危险文件名通配 — 前缀（.env / .env.local / id_rsa / id_rsa.pub 等族）
const DANGEROUS_FILE_PREFIXES: &[&str] = &[".env", "id_rsa", "id_ed25519", "id_ecdsa"];

/// 危险文件名通配 — 后缀（私钥与证书容器）
const DANGEROUS_FILE_SUFFIXES: &[&str] = &[".pem", ".key", ".p12", ".pfx"];

/// 危险目录 — 含敏感配置或可执行扩展，bypass-immune
///
/// 只列跨产品通用的：.ssh/.aws/.gnupg 为凭据目录（3.2）。
/// 产品自己的配置目录（如 Wem 的 .wem，含 permissions/commands/hooks/skills）
/// 由装配时经 sensitive_files 交进来——内核不认识它叫什么
pub const DANGEROUS_DIRECTORIES: &[&str] = &[".git", ".vscode", ".idea", ".ssh", ".aws", ".gnupg"];

/// 大小写归一化（大小写不敏感 FS 防绕过）
///
/// 对照 normalizeCaseForComparison：macOS/Windows 上 .cLauDe/Settings.json
/// 可绕过 endsWith 检查，一律小写化。
fn normalize_case(s: &str) -> String {
    s.to_ascii_lowercase()
}

// ─── Windows 可疑模式（编译一次）──────────────────────────────

struct WindowsPatterns {
    short_name: Regex,             // 8.3 短名 GIT~1
    trailing_dot_workspace: Regex, // 尾点 / 尾空格 .git.
    dos_device: Regex,             // DOS 设备名 .git.CON
    triple_dot: Regex,             // 连续三点 .../file
}

fn windows_patterns() -> &'static WindowsPatterns {
    static PATTERNS: OnceLock<WindowsPatterns> = OnceLock::new();
    // 模式都是字面常量：写错了这里当场炸，比运行时静默失配好
    PATTERNS.get_or_init(|| WindowsPatterns {
        short_name: Regex::new(r"~\d").unwrap(),
        trailing_dot_workspace: Regex::new(r"[.\s]+$").unwrap(),
        dos_device: Regex::new(r"(?i)\.(CON|PRN|AUX|NUL|COM[1-9]|LPT[1-9])$").unwrap(),
        triple_dot: Regex::new(r"(^|/|\\)\.{3,}(/|\\|$)").unwrap(),
    })
}

/// Windows 可疑路径模式检测（跨平台：NTFS 可经 ntfs-3g 挂载到任意 OS）
///
/// 对照 hasSuspiciousWindowsPathPattern。采用"检测而非规范化"策略，
/// 避免文件系统依赖与 TOCTOU 竞态（见 filesystem.ts 注释）。
fn has_suspicious_windows_pattern(path: &str) -> bool {
    // UNC 路径（\\ 或 // 开头）— 网络资源 / 凭据泄露
    if path.starts_with("\\\\") || path.starts_with("//") {
        return true;
    }
    // 长路径前缀（\\?\ / \\.\ / //?\ / //.\）— 绕过规范
    if path.starts_with("\\\\?\\")
        || path.starts_with("\\\\.\\")
        || path.starts_with("//?/")
        || path.starts_with("//./")
    {
        return true;
    }
    let p = windows_patterns();
    if p.short_name.is_match(path) {
        return true;
    }
    if p.trailing_dot_workspace.is_match(path) {
        return true;
    }
    if p.dos_device.is_match(path) {
        return true;
    }
    if p.triple_dot.is_match(path) {
        return true;
    }
    // NTFS 备用数据流（位置 2 后的冒号，跳过盘符 C:）— 仅 Windows 解析冒号语法
    if cfg!(windows) {
        let bytes = path.as_bytes();
        if bytes.len() > 2 && bytes[2..].contains(&b':') {
            return true;
        }
    }
    false
}

/// 路径是否命中危险目录段（任一路径段等于危险目录名，大小写归一）
///
/// 两处来源同等对待：跨产品的 DANGEROUS_DIRECTORIES，以及装配时交给引擎的
/// sensitive_files。**语义：路径中任意一个目录段命中即敏感**（与文件名检查
/// 分开：那边比的是最后一段）。选「任一段命中」而不是「完整前缀匹配」，
/// 是因为工作目录本身可以在任意深度下，写死前缀会随 cwd 变化而失效
fn is_in_dangerous_directory(path: &Path, sensitive_files: &[String]) -> bool {
    for comp in path.components() {
        if let Component::Normal(name) = comp {
            let name_lower = normalize_case(&name.to_string_lossy());
            if DANGEROUS_DIRECTORIES
                .iter()
                .any(|d| normalize_case(d) == name_lower)
                || sensitive_files
                    .iter()
                    .any(|d| normalize_case(d) == name_lower)
            {
                return true;
            }
        }
    }
    false
}

/// 路径文件名是否为危险文件（大小写归一）：精确名单（通用 + 装配给的）+ 前缀族 + 后缀族
fn is_dangerous_file_name(path: &Path, sensitive_files: &[String]) -> bool {
    let Some(fname) = path.file_name() else {
        return false;
    };
    let fname_lower = normalize_case(&fname.to_string_lossy());
    DANGEROUS_FILES
        .iter()
        .any(|f| normalize_case(f) == fname_lower)
        || sensitive_files
            .iter()
            .any(|f| normalize_case(f) == fname_lower)
        || DANGEROUS_FILE_PREFIXES
            .iter()
            .any(|p| fname_lower == *p || fname_lower.starts_with(&format!("{p}.")))
        || DANGEROUS_FILE_SUFFIXES
            .iter()
            .any(|s| fname_lower.ends_with(s))
}

/// 待检查路径集合：原始路径 + 符号链接解析路径
///
/// 对照 getPathsForPermissionCheck：canonicalize 失败（文件不存在等）则仅用原始路径。
fn paths_to_check(path: &Path) -> Vec<PathBuf> {
    let mut v = vec![path.to_path_buf()];
    if let Ok(resolved) = path.canonicalize()
        && resolved != path
    {
        // Windows canonicalize 自动加 \\?\ 长路径前缀（正常行为，非攻击），
        // strip 后再检查（用户手动输入 \\?\ 仍由上面的原始 path 捕获）
        let s = resolved.to_string_lossy().into_owned();
        let stripped = s
            .strip_prefix(r"\\?\")
            .or_else(|| s.strip_prefix(r"\\.\"))
            .map(PathBuf::from)
            .unwrap_or(resolved);
        v.push(stripped);
    }
    v
}

/// 综合安全检查 — bypass-immune
///
/// 返回 None = 安全；Some(reason) = 危险（调用方应返回 Ask，
/// 即使处于 Bypass 模式）。
///
/// 对照 checkPathSafetyForAutoEdit。sensitive_files 是装配时交给引擎的产品
/// 敏感名（配置文件名与配置目录名，含密钥那类），与通用名单同等对待：
/// 任一路径段命中即敏感
pub fn check_path_safety(path: &Path, sensitive_files: &[String]) -> Option<&'static str> {
    for p in paths_to_check(path) {
        let s = p.to_string_lossy();
        if has_suspicious_windows_pattern(&s) {
            return Some(
                "path contains a suspicious pattern (UNC/8.3/ADS/trailing-dot) requiring manual approval",
            );
        }
        if is_in_dangerous_directory(&p, sensitive_files) {
            return Some("path is inside a sensitive directory (.git/.vscode/.idea)");
        }
        if is_dangerous_file_name(&p, sensitive_files) {
            return Some("path targets a sensitive file (wem.json/shell config/.mcp.json)");
        }
    }
    None
}
