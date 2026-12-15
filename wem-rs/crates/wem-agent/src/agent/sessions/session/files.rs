//! 工作目录的只读视图：列目录、读文件、取元信息（fs.list / fs.read / fs.stat）。
//!
//! 三件事共用一条边界：路径必须落在本会话主 agent 的工作目录之内——词法先判
//! `..` 与越界，canonicalize 之后再判一次（挡符号链接指到外面），然后过权限门。
//! 权限门就是 read_file 工具用的那个引擎、那套规则，这里不另造一份。
//!
//! 两套调用面住在这里，因为边界与权限只有一份：`list_files` 是 @ 文件候选
//!（跳过隐藏文件、一层 200 条）；`fs_list` / `fs_read` / `fs_stat` 是桌面端
//! 文件树与代码预览（带大小与修改时间，带截断标记）。三条都只读，没有写入接口。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use tokio::io::AsyncReadExt as _;

use wem_agent_core::agent::permission::{Decision, PermissionEngine, ToolFacts};

use crate::agent::sessions::{
    DirectoryEntry, DirectoryListing, FileEntry, FileStat, FileView, FileViewError,
    FileWriteConflict, FileWriteOutcome,
};
use crate::repo::agent_repo::main_agent_key;

use super::state::Session;

/// @ 文件候选一层最多回这么多条（与桌面端 fs:readdir 对齐）
const READDIR_RETURN_LIMIT: usize = 200;
/// @ 文件候选的扫描上限：先排序再截断，所以要扫够一个目录组
const READDIR_SCAN_LIMIT: usize = 400;
/// fs.list 一页最多回这么多条
const LIST_LIMIT: usize = 500;
/// fs.read 单次最多给的字节数（代码预览够看几屏）
const READ_MAX_BYTES: usize = 256 * 1024;
/// fs.read 单次最多给的行数（单行超长的文件靠它兜底）
const READ_MAX_LINES: usize = 4000;
/// 二进制嗅探窗口：只看开头这么多字节里有没有 NUL
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

/// 目录里的一项的原始事实：排序与两个调用面都从它取
struct DirItem {
    name: String,
    path: PathBuf,
    meta: std::fs::Metadata,
}

impl Session {
    // ─── 边界与权限（两套调用面共用）─────────────────

    /// 工作目录（canonicalize 过的绝对路径）：越界判定的基准
    async fn working_root(&self) -> Result<PathBuf, FileViewError> {
        let working_dir = self
            .config_of(&main_agent_key(&self.id))
            .map(|config| config.working_dir)
            .unwrap_or_default();
        tokio::fs::canonicalize(&working_dir)
            .await
            .map_err(|e| FileViewError::BadRequest(format!("读取工作目录失败：{e}")))
    }

    /// 把请求路径收进工作目录并展开成真实路径。空串 = 工作目录本身
    async fn resolve_within(&self, path: &str) -> Result<PathBuf, FileViewError> {
        resolve_within(&self.working_root().await?, path).await
    }

    /// 读一层目录的条目（名字 + 绝对路径），不排序也不截断
    async fn read_dir_names(base: &Path) -> Result<Vec<(String, PathBuf)>, FileViewError> {
        read_dir_names(base).await
    }

    /// 一条目录项的元信息。类型用 metadata（跟随符号链接）：链接指向目录就该
    /// 显示成目录。单条读不到（刚被删、没权限）就跳过——一个坏项不该拖垮整层
    async fn dir_item(name: String, path: PathBuf) -> Option<DirItem> {
        dir_item(name, path).await
    }

    // ─── session.list_files：@ 文件候选 ────────────────

    /// 列工作目录（或其中某子目录）的一层内容（session.list_files RPC；
    /// webview 的 @ 文件候选数据源）。只允许工作目录内；隐藏文件跳过
    ///（对齐桌面端 fs:readdir 的行为）；一层最多 READDIR_RETURN_LIMIT 条
    pub async fn list_files(&self, subdir: Option<&str>) -> Result<Vec<FileEntry>, String> {
        let base = self
            .resolve_within(subdir.unwrap_or_default())
            .await
            .map_err(|error| error.to_string())?;
        let names = Session::read_dir_names(&base)
            .await
            .map_err(|error| error.to_string())?;
        let mut items = Vec::new();
        // 只扫够一个目录组：@ 候选是启发式列表，不值得为它 stat 一整层
        for (name, path) in names.into_iter().take(READDIR_SCAN_LIMIT) {
            // 隐藏文件跳过（与桌面端 main 的 fs:readdir 一致）
            if name.starts_with('.') {
                continue;
            }
            if let Some(item) = Session::dir_item(name, path).await {
                items.push(item);
            }
        }
        // 目录在前、同组按名排序（与桌面端一致）；先排序再截断
        items.sort_by(|a, b| {
            b.meta
                .is_dir()
                .cmp(&a.meta.is_dir())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        items.truncate(READDIR_RETURN_LIMIT);
        Ok(items
            .into_iter()
            .map(|item| FileEntry {
                name: item.name,
                path: item.path.to_string_lossy().into_owned(),
                is_directory: item.meta.is_dir(),
                is_file: item.meta.is_file(),
            })
            .collect())
    }

    // ─── fs.list / fs.read / fs.stat：文件树与代码预览 ──────────
    //
    // 实现是下面按文件夹的那一份：会话只是「根与引擎从哪儿取」的一个来源，
    // 校验与列目录只有一份代码

    pub async fn fs_list(
        &self,
        path: &str,
        offset: usize,
        limit: Option<usize>,
    ) -> Result<DirectoryListing, FileViewError> {
        let root = self.working_root().await?;
        let permission = self.runtime().lock().await.permission.clone();
        fs_list_in(&root, permission.as_ref(), path, offset, limit).await
    }

    pub async fn fs_read(&self, path: &str) -> Result<FileView, FileViewError> {
        let root = self.working_root().await?;
        let permission = self.runtime().lock().await.permission.clone();
        fs_read_in(&root, permission.as_ref(), path).await
    }

    pub async fn fs_stat(&self, path: &str) -> Result<FileStat, FileViewError> {
        let root = self.working_root().await?;
        let permission = self.runtime().lock().await.permission.clone();
        fs_stat_in(&root, permission.as_ref(), path).await
    }
}

// ─── 文件夹作用域入口（没有会话也能用）───────────────────────────
//
// 文件树是文件夹的属性，不是会话的属性：打开文件夹就该能列目录。根与引擎由
// 调用方给——会话入口给「会话工作目录 + 会话引擎」，文件夹入口给「文件夹 +
// 全局/文件夹规则引擎」，校验与读取是同一份代码

/// 该文件夹的权限引擎：全局规则 + 该文件夹的规则（引擎本来就加载这两层）。
/// 没有会话时用它
pub fn engine_for(folder: &Path) -> PermissionEngine {
    PermissionEngine::new(
        folder,
        vec![
            wem_layout::CONFIG_DIR_NAME.to_string(),
            wem_layout::CONFIG_FILE_NAME.to_string(),
        ],
    )
}

/// fs.list：一层目录的一页。空字符串 = 根本身。分页稳定：整层按名字排序
///（大小写归一，再按原名破平）之后才切片，翻页不漏也不重
pub async fn fs_list_in(
    root: &Path,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
    offset: usize,
    limit: Option<usize>,
) -> Result<DirectoryListing, FileViewError> {
    // 诊断用（越界报错查清后删）：原样记下客户端送来的两个字符串，不格式化
    tracing::warn!(folder = ?root, path = ?path, "fs.list 请求参数");
    let base = resolve_within(root, path).await?;
    authorize(engine, &base, "read_file").await?;
    if !tokio::fs::metadata(&base)
        .await
        .map_err(|e| FileViewError::BadRequest(format!("读取失败：{e}")))?
        .is_dir()
    {
        return Err(FileViewError::BadRequest(
            "不是一个目录：文件用 fs.read".to_string(),
        ));
    }
    let limit = limit.unwrap_or(LIST_LIMIT).min(LIST_LIMIT);
    let mut names = read_dir_names(&base).await?;
    // 名字排序是分页稳定的全部依据：两次调用拿到同一个顺序，切片才不重不漏
    names.sort_by(|a, b| {
        a.0.to_lowercase()
            .cmp(&b.0.to_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });
    let total = names.len();
    let page: Vec<(String, PathBuf)> = names
        .into_iter()
        .skip(offset.min(total))
        .take(limit)
        .collect();
    let mut entries = Vec::with_capacity(page.len());
    for (name, path) in page {
        if let Some(item) = dir_item(name, path).await {
            entries.push(DirectoryEntry {
                name: item.name,
                path: display_path(&item.path),
                is_directory: item.meta.is_dir(),
                // 各文件系统的「目录大小」没有可比含义：不报就写 None
                size_bytes: (!item.meta.is_dir()).then(|| item.meta.len()),
                modified_at: rfc3339(item.meta.modified().ok()),
            });
        }
    }
    let has_more = offset.saturating_add(entries.len()) < total;
    Ok(DirectoryListing { entries, has_more })
}

/// 读一层目录的条目（名字 + 绝对路径），不排序也不截断
async fn read_dir_names(base: &Path) -> Result<Vec<(String, PathBuf)>, FileViewError> {
    let mut entries = tokio::fs::read_dir(base)
        .await
        .map_err(|e| FileViewError::BadRequest(format!("读取目录失败：{e}")))?;
    let mut names = Vec::new();
    loop {
        let entry = match entries.next_entry().await {
            Ok(entry) => entry,
            // 读目录中途出错要报出来：当成「读完了」会返回半份列表
            Err(error) => {
                return Err(FileViewError::BadRequest(format!("读取目录失败：{error}")));
            }
        };
        let Some(entry) = entry else { break };
        names.push((
            entry.file_name().to_string_lossy().into_owned(),
            entry.path(),
        ));
    }
    Ok(names)
}

/// 一条目录项的元信息。类型用 metadata（跟随符号链接）：链接指向目录就该显示成
/// 目录。单条读不到（刚被删、没权限）就跳过——一个坏项不该拖垮整层
async fn dir_item(name: String, path: PathBuf) -> Option<DirItem> {
    let meta = tokio::fs::metadata(&path).await.ok()?;
    Some(DirItem { name, path, meta })
}

/// fs.read：文件内容视图。二进制只给标记，超上限给截断标记 + 真实大小
pub async fn fs_read_in(
    root: &Path,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
) -> Result<FileView, FileViewError> {
    // 诊断用（越界报错查清后删）：原样记下客户端送来的两个字符串，不格式化
    tracing::warn!(folder = ?root, path = ?path, "fs.read 请求参数");
    let target = resolve_within(root, path).await?;
    authorize(engine, &target, "read_file").await?;
    let meta = tokio::fs::metadata(&target)
        .await
        .map_err(|e| FileViewError::BadRequest(format!("读取失败：{e}")))?;
    if meta.is_dir() {
        return Err(FileViewError::BadRequest(
            "这是一个目录：目录用 fs.list".to_string(),
        ));
    }
    let size_bytes = meta.len();
    let path = display_path(&target);

    // 边读边算版本：预览只留开头这一段，但 version 必须是**完整字节**的哈希——
    // 否则被截断的大文件打开后一保存就撞冲突
    let mut hasher = wem_agent_core::agent::tools::file_tracker::VersionHasher::new();
    let mut head = Vec::new();
    {
        let mut file = tokio::fs::File::open(&target)
            .await
            .map_err(|e| FileViewError::BadRequest(format!("读取失败：{e}")))?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let read = file
                .read(&mut buf)
                .await
                .map_err(|e| FileViewError::BadRequest(format!("读取失败：{e}")))?;
            if read == 0 {
                break;
            }
            hasher.update(&buf[..read]);
            let keep = (READ_MAX_BYTES + 4).saturating_sub(head.len());
            if keep > 0 {
                head.extend_from_slice(&buf[..read.min(keep)]);
            }
        }
    }
    let version = hasher.finish();
    // 二进制：开头有 NUL，或者中途有真非法的 UTF-8 字节（不是被我们截断的那种）
    if head[..head.len().min(BINARY_SNIFF_BYTES)].contains(&0) {
        return Ok(binary_view(path, version, size_bytes));
    }
    let mut content = match String::from_utf8(head) {
        Ok(text) => text,
        Err(error) if error.utf8_error().error_len().is_some() => {
            return Ok(binary_view(path, version, size_bytes));
        }
        // 末尾正好切在一个字符中间：是文本，只是我们截断了
        Err(error) => {
            let valid = error.utf8_error().valid_up_to();
            String::from_utf8_lossy(&error.as_bytes()[..valid]).into_owned()
        }
    };
    // 字节上限切在字符边界上
    if content.len() > READ_MAX_BYTES {
        let mut end = READ_MAX_BYTES;
        while !content.is_char_boundary(end) {
            end -= 1;
        }
        content.truncate(end);
    }
    // 行上限：保留前 READ_MAX_LINES 行
    let lines: Vec<usize> = content
        .match_indices('\n')
        .map(|(index, _)| index)
        .collect();
    if lines.len() >= READ_MAX_LINES {
        content.truncate(lines[READ_MAX_LINES - 1] + 1);
    }
    let returned_bytes = content.len() as u64;
    Ok(FileView {
        path,
        version,
        size_bytes,
        is_binary: false,
        truncated: returned_bytes < size_bytes,
        content,
        returned_bytes,
    })
}

/// fs.stat：存在性、大小、修改时间、是文件还是目录
pub async fn fs_stat_in(
    root: &Path,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
) -> Result<FileStat, FileViewError> {
    let target = resolve_within(root, path).await?;
    authorize(engine, &target, "read_file").await?;
    let meta = tokio::fs::metadata(&target)
        .await
        .map_err(|e| FileViewError::BadRequest(format!("读取失败：{e}")))?;
    Ok(FileStat {
        path: display_path(&target),
        is_file: meta.is_file(),
        is_directory: meta.is_dir(),
        size_bytes: if meta.is_file() { meta.len() } else { 0 },
        modified_at: rfc3339(meta.modified().ok()),
    })
}

/// 把请求路径收进根目录并展开成真实路径。空串 = 根本身
async fn resolve_within(root: &Path, path: &str) -> Result<PathBuf, FileViewError> {
    // 根先展开：Windows 的 canonicalize 会给结果加 `\\?\` 前缀，根不展开的话
    // 下面拿它做前缀比对必然失败（调用方给的是普通路径）
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .map_err(|error| FileViewError::BadRequest(format!("文件夹不存在：{error}")))?;
    let root = canonical_root.as_path();
    let requested = if path.is_empty() {
        root.to_path_buf()
    } else {
        wem_layout::contained_path(root, Path::new(path)).map_err(|error| {
            // 越界被拒时把两个真实字符串记下来：这类报错排查起来最费时的部分就是
            // 「客户端到底传了什么形态的路径」
            tracing::warn!(
                folder = %root.display(),
                path = %path,
                %error,
                "fs 路径越界被拒"
            );
            FileViewError::Denied(error)
        })?
    };
    let resolved =
        tokio::fs::canonicalize(&requested)
            .await
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => {
                    FileViewError::NotFound(requested.display().to_string())
                }
                _ => FileViewError::BadRequest(format!(
                    "读取失败（{}）：{error}",
                    requested.display()
                )),
            })?;
    // 符号链接解析之后再判一次：canonicalize 会把链接展开到真实位置
    wem_layout::contained_path(root, &resolved).map_err(|error| {
        tracing::warn!(
            folder = %root.display(),
            resolved = %resolved.display(),
            %error,
            "fs 路径展开后越界被拒"
        );
        FileViewError::Denied(error)
    })?;
    Ok(resolved)
}

/// 写目标：可能还不存在（新建），所以只展开**父目录**、文件名照拼；
/// 已存在的照常整条展开再判一次越界。两条路都必须落在根之内
async fn resolve_write_target(root: &Path, path: &str) -> Result<PathBuf, FileViewError> {
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .map_err(|error| FileViewError::BadRequest(format!("文件夹不存在：{error}")))?;
    let root = canonical_root.as_path();
    if path.is_empty() {
        return Err(FileViewError::BadRequest("不是一个文件".to_string()));
    }
    let requested =
        wem_layout::contained_path(root, Path::new(path)).map_err(FileViewError::Denied)?;
    // 已存在：整条展开，链接也要判
    if let Ok(resolved) = tokio::fs::canonicalize(&requested).await {
        wem_layout::contained_path(root, &resolved).map_err(FileViewError::Denied)?;
        return Ok(resolved);
    }
    // 还不存在：父目录必须真实存在且在根内，文件名原样拼回去
    let parent = requested
        .parent()
        .ok_or_else(|| FileViewError::BadRequest("路径没有父目录".to_string()))?;
    let name = requested
        .file_name()
        .ok_or_else(|| FileViewError::BadRequest("路径没有文件名".to_string()))?;
    let parent = tokio::fs::canonicalize(parent)
        .await
        .map_err(|error| FileViewError::BadRequest(format!("文件夹不存在：{error}")))?;
    wem_layout::contained_path(root, &parent).map_err(FileViewError::Denied)?;
    Ok(parent.join(name))
}

/// 权限门：与 read_file 工具同一个引擎、同一条判定。只读预览没有审批窗口，
/// Ask 与 Deny 一样按拒绝处理——放行 Ask 等于绕过用户写下的规则
async fn authorize(
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &Path,
    tool: &str,
) -> Result<(), FileViewError> {
    let paths = [PathBuf::from(display_path(path))];
    let decision = engine.lock().await.check(&ToolFacts {
        name: tool,
        paths: &paths,
        command: None,
        provider_verdict: None,
    });
    match decision {
        Decision::Allow { .. } => Ok(()),
        Decision::Ask { message, .. } | Decision::Deny { message, .. } => {
            Err(FileViewError::Denied(message))
        }
    }
}

/// 二进制文件的内容视图：只给标记与真实大小，正文空
/// fs.write：按版本写。expected_version=None 只许新建；Some(v) 必须等于磁盘当前版本。
/// 成功与冲突都走正常返回（业务分支不用错误码），错误只留给越界/IO/鉴权
pub async fn fs_write_in(
    root: &Path,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
    content: &str,
    expected_version: Option<&str>,
) -> Result<FileWriteOutcome, FileViewError> {
    let target = resolve_write_target(root, path).await?;
    authorize(engine, &target, "write_file").await?;
    let current = tokio::fs::read(&target).await.ok();
    let current_version = current
        .as_ref()
        .map(|bytes| wem_agent_core::agent::tools::file_tracker::content_version(bytes));
    let allowed = match (expected_version, &current_version) {
        // 只许新建：文件不在才放行
        (None, None) => true,
        (None, Some(_)) => false,
        // 期望有版本：必须与磁盘上那一份一致
        (Some(expected), Some(current)) => expected == current,
        (Some(_), None) => false,
    };
    if !allowed {
        return Ok(FileWriteOutcome {
            version: None,
            conflict: Some(FileWriteConflict {
                current_version,
                content: current
                    .as_deref()
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                    .unwrap_or_default(),
            }),
        });
    }
    atomic_write(&target, content.as_bytes())?;
    Ok(FileWriteOutcome {
        version: Some(wem_agent_core::agent::tools::file_tracker::content_version(
            content.as_bytes(),
        )),
        conflict: None,
    })
}

/// 原子写：同目录临时文件 + rename。落盘要么整份新的、要么整份旧的——半截文件
/// 不会出现；写失败时临时文件随 drop 删掉。fs.write 与 write_file 共用这一份
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), FileViewError> {
    use std::io::Write as _;
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)
        .map_err(|e| FileViewError::BadRequest(format!("写入失败：{e}")))?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|e| FileViewError::BadRequest(format!("写入失败：{e}")))?;
    temp.write_all(bytes)
        .map_err(|e| FileViewError::BadRequest(format!("写入失败：{e}")))?;
    temp.flush()
        .map_err(|e| FileViewError::BadRequest(format!("写入失败：{e}")))?;
    temp.persist(path)
        .map_err(|e| FileViewError::BadRequest(format!("写入失败：{}", e.error)))?;
    Ok(())
}

/// 二进制文件的内容视图：只给标记与真实大小，正文空
fn binary_view(path: String, version: String, size_bytes: u64) -> FileView {
    FileView {
        path,
        version,
        size_bytes,
        is_binary: true,
        content: String::new(),
        truncated: false,
        returned_bytes: 0,
    }
}

/// 文件时间按 RFC3339 交出（与发现文件、日志同一口径）
fn rfc3339(time: Option<SystemTime>) -> Option<String> {
    time.map(|time| chrono::DateTime::<chrono::Utc>::from(time).to_rfc3339())
}

/// 对外表示用普通路径：Windows 的 canonicalize 会加 `\\?\` 长路径前缀，
/// 权限门的「可疑模式」判定把它当 UNC 路径拒掉，界面也不该看见它
fn display_path(path: &Path) -> String {
    let text = path.to_string_lossy();
    match text
        .strip_prefix(r"\\?\")
        .or_else(|| text.strip_prefix(r"\\.\"))
    {
        Some(stripped) => stripped.to_string(),
        None => text.into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 唯一判据：**没有会话**也能列目录——文件树是文件夹的属性，打开文件夹
    /// 就该看见内容，不必先发一句话建会话
    #[tokio::test]
    async fn the_tree_lists_without_any_session() {
        // 家目录与数据根搬到临时目录：权限引擎读的是那里的全局规则
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        std::fs::write(dir.path().join("a.txt"), "hi").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        let engine = tokio::sync::Mutex::new(engine_for(dir.path()));

        let listing = fs_list_in(dir.path(), &engine, "", 0, None)
            .await
            .expect("没有会话也要能列目录");

        assert_eq!(listing.entries.len(), 2, "{:?}", listing.entries);
        assert!(listing.entries.iter().any(|e| e.name == "a.txt"));
        assert!(
            listing
                .entries
                .iter()
                .any(|e| e.name == "sub" && e.is_directory)
        );
        assert!(!listing.has_more);
    }

    /// 越界仍然拒：按文件夹入口的校验与会话入口是同一条
    #[tokio::test]
    async fn paths_outside_the_folder_are_still_refused() {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let engine = tokio::sync::Mutex::new(engine_for(dir.path()));

        for path in [
            "../",
            "sub/../../..",
            &dir.path().join("..").to_string_lossy(),
        ] {
            let error = fs_list_in(dir.path(), &engine, path, 0, None)
                .await
                .expect_err("越界必须拒");
            assert!(
                matches!(error, FileViewError::Denied(_)),
                "{path} 应被边界拒: {error}"
            );
        }
    }

    // ─── fs.write：按版本写 ────────────────────────────────

    fn write_engine(dir: &Path) -> tokio::sync::Mutex<PermissionEngine> {
        tokio::sync::Mutex::new(engine_for(dir))
    }

    /// 新建：expected_version=None 且文件不存在 → 写成，交回新版本
    #[tokio::test]
    async fn fs_write_creates_a_new_file() {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let engine = write_engine(dir.path());

        let outcome = fs_write_in(dir.path(), &engine, "new.txt", "hello", None)
            .await
            .expect("新建应成功");

        assert!(outcome.conflict.is_none());
        assert!(outcome.version.is_some());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("new.txt")).unwrap(),
            "hello"
        );
    }

    /// 覆盖：版本与磁盘一致 → 写成，交回新版本
    #[tokio::test]
    async fn fs_write_overwrites_when_the_version_matches() {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let engine = write_engine(dir.path());
        let first = fs_write_in(dir.path(), &engine, "a.txt", "v1", None)
            .await
            .expect("新建");

        let second = fs_write_in(dir.path(), &engine, "a.txt", "v2", first.version.as_deref())
            .await
            .expect("版本一致应写成");

        assert!(second.conflict.is_none());
        assert_ne!(second.version, first.version, "内容变了版本就变");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "v2"
        );
    }

    /// 版本不符：**正常返回**冲突（不走错误码），带磁盘上的 current_version 与内容
    #[tokio::test]
    async fn fs_write_reports_a_conflict_when_the_version_is_stale() {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let engine = write_engine(dir.path());
        fs_write_in(dir.path(), &engine, "a.txt", "from disk", None)
            .await
            .expect("新建");

        let outcome = fs_write_in(dir.path(), &engine, "a.txt", "mine", Some("stale"))
            .await
            .expect("冲突是正常返回");

        assert!(outcome.version.is_none());
        let conflict = outcome.conflict.expect("应带回冲突");
        assert!(conflict.current_version.is_some());
        assert_eq!(conflict.content, "from disk");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "from disk",
            "冲突时磁盘一个字节都不许动"
        );
    }

    /// expected_version=None 只许新建：文件已存在就是冲突，不覆盖
    #[tokio::test]
    async fn fs_write_null_version_refuses_an_existing_file() {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let engine = write_engine(dir.path());
        fs_write_in(dir.path(), &engine, "a.txt", "keep me", None)
            .await
            .expect("新建");

        let outcome = fs_write_in(dir.path(), &engine, "a.txt", "clobber", None)
            .await
            .expect("冲突是正常返回");

        assert!(outcome.version.is_none());
        assert_eq!(outcome.conflict.expect("应带回冲突").content, "keep me");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "keep me"
        );
    }

    /// 原子写：写成之后目录里只剩目标文件（临时文件已 rename 掉）；写不进去时
    /// 也不留残骸
    #[tokio::test]
    async fn atomic_write_leaves_no_temp_file_behind() {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("x.txt");

        atomic_write(&target, b"content").expect("写成功");

        let names: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            vec!["x.txt".to_string()],
            "不许残留临时文件: {names:?}"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "content");
    }

    // ─── fs.read 的 version：编辑器的 baseVersion ──────────────

    /// 同一个文件读两次 version 相同（客户端拿它当 baseVersion，绝不能抖）
    #[tokio::test]
    async fn fs_read_version_is_stable_for_the_same_file() {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        let engine = write_engine(dir.path());

        let first = fs_read_in(dir.path(), &engine, "a.txt").await.expect("读");
        let second = fs_read_in(dir.path(), &engine, "a.txt").await.expect("读");

        assert_eq!(first.version, second.version);
        assert!(!first.version.is_empty());
    }

    /// 内容变了 version 就变
    #[tokio::test]
    async fn fs_read_version_changes_when_the_content_changes() {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let engine = write_engine(dir.path());
        std::fs::write(dir.path().join("a.txt"), "v1").unwrap();
        let before = fs_read_in(dir.path(), &engine, "a.txt").await.expect("读");

        std::fs::write(dir.path().join("a.txt"), "v2").unwrap();
        let after = fs_read_in(dir.path(), &engine, "a.txt").await.expect("读");

        assert_ne!(before.version, after.version);
    }

    /// 被截断的大文件：返回的正文只是开头一段，但 version 仍是完整字节的哈希
    /// ——否则打开大文件后一保存就撞冲突
    #[tokio::test]
    async fn fs_read_version_hashes_the_whole_file_even_when_truncated() {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let engine = write_engine(dir.path());
        let full = "a".repeat(READ_MAX_BYTES + 1024);
        std::fs::write(dir.path().join("big.txt"), &full).unwrap();

        let view = fs_read_in(dir.path(), &engine, "big.txt")
            .await
            .expect("读");

        assert!(view.truncated, "这个大小必然被截断");
        assert!(view.content.len() < full.len(), "正文只给前面一段");
        assert_eq!(
            view.version,
            wem_agent_core::agent::tools::file_tracker::content_version(full.as_bytes()),
            "version 必须是完整字节的哈希，不是截断后那段的"
        );
    }
}
