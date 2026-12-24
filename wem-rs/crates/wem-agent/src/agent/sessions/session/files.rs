//! 工作目录的文件树：列目录、读文件、按版本写，以及新建 / 改名 / 删除
//! （fs.list / fs.read / fs.write / fs.create / fs.rename / fs.delete）。
//!
//! 六件事共用一条边界：路径必须落在允许范围之内——词法先判 `..` 与越界，
//! canonicalize 之后再判一次（挡符号链接指到外面），然后过权限门。权限门就是
//! read_file / write_file 工具用的那个引擎、那套规则，这里不另造一份。
//!
//! 两套调用面住在这里，因为边界与权限只有一份：会话入口的 `fs_list` / `fs_read`
//! 与按文件夹入口的那一份。写入只有 fs.write 一条，落盘走 tools 的原子写；
//! fs.create / fs.rename / fs.delete 也住这里，共用同一条边界与权限门。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use tokio::io::AsyncReadExt as _;

use wem_agent_core::agent::permission::{Decision, PermissionEngine, ToolFacts};

use super::state::Session;
use crate::agent::permission::home_dir;
use crate::agent::sessions::{
    DirectoryEntry, DirectoryListing, FileReadError, FileReadResult, FileWriteConflict,
    FileWriteOutcome,
};

/// fs.list 一页最多回这么多条
const LIST_MAX_ENTRIES: usize = 500;
/// fs.read 单次最多给的字节数（代码预览够看几屏）
const READ_MAX_BYTES: usize = 256 * 1024;
/// fs.read 单次最多给的行数（单行超长的文件靠它兜底）
const READ_MAX_LINES: usize = 4000;
/// 二进制嗅探窗口：只看开头这么多字节里有没有 NUL
const BINARY_SNIFF_BYTES: usize = 8 * 1024;

impl Session {
    // ─── 边界与权限（两套调用面共用）─────────────────

    /// 工作目录（canonicalize 过的绝对路径）：越界判定的基准
    async fn working_root(&self) -> Result<PathBuf, FileReadError> {
        let working_dir = self
            .working_dir_of(crate::agent::sessions::MAIN_AGENT_ID)
            .await
            .unwrap_or_default();
        tokio::fs::canonicalize(&working_dir)
            .await
            .map_err(|e| FileReadError::BadRequest(format!("读取工作目录失败：{e}")))
    }

    // ─── fs.list / fs.read：文件树与代码预览 ────────────────────
    //
    // 实现是下面按文件夹的那一份：会话只是「根与引擎从哪儿取」的一个来源，
    // 校验与列目录只有一份代码

    pub async fn fs_list(
        &self,
        path: &str,
        offset: usize,
        limit: Option<usize>,
    ) -> Result<DirectoryListing, FileReadError> {
        let root = self.working_root().await?;
        let permission = self.runtime().lock().await.permission();
        fs_list_in(&root, permission.as_ref(), path, offset, limit).await
    }

    pub async fn fs_read(&self, path: &str) -> Result<FileReadResult, FileReadError> {
        let root = self.working_root().await?;
        let permission = self.runtime().lock().await.permission();
        fs_read_in(&root, permission.as_ref(), path).await
    }
}

// ─── 文件夹作用域入口（没有会话也能用）───────────────────────────
//
// 文件树是文件夹的属性，不是会话的属性：打开文件夹就该能列目录。根与引擎由
// 调用方给——会话入口给「会话工作目录 + 会话引擎」，文件夹入口给「文件夹 +
// 全局/文件夹规则引擎」，校验与读取是同一份代码

/// 该文件夹的权限引擎：全局规则 + 该文件夹的规则（引擎本来就加载这两层）。
/// 只有测试用它（真实路径走会话引擎或 registry 装配）
#[cfg(test)]
use crate::agent::permission::engine_for;

/// fs.list：一层目录的一页。空字符串 = 根本身。分页稳定：整层按名字排序
///（大小写归一，再按原名破平）之后才切片，翻页不漏也不重
pub async fn fs_list_in(
    root: &Path,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
    offset: usize,
    limit: Option<usize>,
) -> Result<DirectoryListing, FileReadError> {
    // 诊断用（越界报错查清后删）：原样记下客户端送来的两个字符串，不格式化
    tracing::warn!(folder = ?root, path = ?path, "fs.list 请求参数");
    let base = resolve_within(root, path).await?;
    authorize(engine, &base, "read_file").await?;
    if !tokio::fs::metadata(&base)
        .await
        .map_err(|e| FileReadError::BadRequest(format!("读取失败：{e}")))?
        .is_dir()
    {
        return Err(FileReadError::BadRequest(
            "不是一个目录：文件用 fs.read".to_string(),
        ));
    }
    let limit = limit.unwrap_or(LIST_MAX_ENTRIES).min(LIST_MAX_ENTRIES);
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
        if let Some(entry) = dir_entry(name, path).await {
            entries.push(entry);
        }
    }
    let has_more = offset.saturating_add(entries.len()) < total;
    Ok(DirectoryListing { entries, has_more })
}

/// 读一层目录的条目（名字 + 绝对路径），不排序也不截断
async fn read_dir_names(base: &Path) -> Result<Vec<(String, PathBuf)>, FileReadError> {
    let mut entries = tokio::fs::read_dir(base)
        .await
        .map_err(|e| FileReadError::BadRequest(format!("读取目录失败：{e}")))?;
    let mut names = Vec::new();
    loop {
        let entry = match entries.next_entry().await {
            Ok(entry) => entry,
            // 读目录中途出错要报出来：当成「读完了」会返回半份列表
            Err(error) => {
                return Err(FileReadError::BadRequest(format!("读取目录失败：{error}")));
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

/// 一条目录项。类型用 metadata（跟随符号链接）：链接指向目录就该显示成目录。
/// 单条读不到（刚被删、没权限）就跳过——一个坏项不该拖垮整层
async fn dir_entry(name: String, path: PathBuf) -> Option<DirectoryEntry> {
    let meta = tokio::fs::metadata(&path).await.ok()?;
    Some(DirectoryEntry {
        name,
        path: display_path(&path),
        is_directory: meta.is_dir(),
        // 各文件系统的「目录大小」没有可比含义：不报就写 None
        size_bytes: (!meta.is_dir()).then(|| meta.len()),
        modified_at: rfc3339(meta.modified().ok()),
    })
}

/// fs.read：文件内容视图。二进制只给标记，超上限给截断标记 + 真实大小
pub async fn fs_read_in(
    root: &Path,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
) -> Result<FileReadResult, FileReadError> {
    // 诊断用（越界报错查清后删）：原样记下客户端送来的两个字符串，不格式化
    tracing::warn!(folder = ?root, path = ?path, "fs.read 请求参数");
    let target = resolve_within(root, path).await?;
    authorize(engine, &target, "read_file").await?;
    let meta = tokio::fs::metadata(&target)
        .await
        .map_err(|e| FileReadError::BadRequest(format!("读取失败：{e}")))?;
    if meta.is_dir() {
        return Err(FileReadError::BadRequest(
            "这是一个目录：目录用 fs.list".to_string(),
        ));
    }
    let size_bytes = meta.len();
    let path = display_path(&target);

    // 边读边算版本：预览只留开头这一段，但 version 必须是**完整字节**的哈希——
    // 否则被截断的大文件打开后一保存就撞冲突
    let mut hasher = crate::agent::tools::file_facts::VersionHasher::new();
    let mut head = Vec::new();
    {
        let mut file = tokio::fs::File::open(&target)
            .await
            .map_err(|e| FileReadError::BadRequest(format!("读取失败：{e}")))?;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let read = file
                .read(&mut buf)
                .await
                .map_err(|e| FileReadError::BadRequest(format!("读取失败：{e}")))?;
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
    Ok(FileReadResult {
        path,
        version,
        size_bytes,
        is_binary: false,
        truncated: returned_bytes < size_bytes,
        content,
        returned_bytes,
    })
}

/// 把请求路径收进根目录并展开成真实路径。空串 = 根本身
async fn resolve_within(root: &Path, path: &str) -> Result<PathBuf, FileReadError> {
    // 根先展开：Windows 的 canonicalize 会给结果加 `\\?\` 前缀，根不展开的话
    // 下面拿它做前缀比对必然失败（调用方给的是普通路径）
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .map_err(|error| FileReadError::BadRequest(format!("文件夹不存在：{error}")))?;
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
            FileReadError::Denied(error)
        })?
    };
    let resolved =
        tokio::fs::canonicalize(&requested)
            .await
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => {
                    FileReadError::NotFound(requested.display().to_string())
                }
                _ => FileReadError::BadRequest(format!(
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
        FileReadError::Denied(error)
    })?;
    Ok(resolved)
}

/// 写目标：可能还不存在（新建），所以只展开**父目录**、文件名照拼；
/// 已存在的照常整条展开再判一次越界。两条路都必须落在根之内
async fn resolve_write_target(root: &Path, path: &str) -> Result<PathBuf, FileReadError> {
    let canonical_root = tokio::fs::canonicalize(root)
        .await
        .map_err(|error| FileReadError::BadRequest(format!("文件夹不存在：{error}")))?;
    let root = canonical_root.as_path();
    if path.is_empty() {
        return Err(FileReadError::BadRequest("不是一个文件".to_string()));
    }
    let requested =
        wem_layout::contained_path(root, Path::new(path)).map_err(FileReadError::Denied)?;
    // 已存在：整条展开，链接也要判
    if let Ok(resolved) = tokio::fs::canonicalize(&requested).await {
        wem_layout::contained_path(root, &resolved).map_err(FileReadError::Denied)?;
        return Ok(resolved);
    }
    // 还不存在：父目录必须真实存在且在根内，文件名原样拼回去
    let parent = requested
        .parent()
        .ok_or_else(|| FileReadError::BadRequest("路径没有父目录".to_string()))?;
    let name = requested
        .file_name()
        .ok_or_else(|| FileReadError::BadRequest("路径没有文件名".to_string()))?;
    let parent = tokio::fs::canonicalize(parent)
        .await
        .map_err(|error| FileReadError::BadRequest(format!("文件夹不存在：{error}")))?;
    wem_layout::contained_path(root, &parent).map_err(FileReadError::Denied)?;
    Ok(parent.join(name))
}

/// 权限门：与 read_file / write_file 工具同一个引擎、同一条判定。文件树操作没有
/// 审批窗口，Ask 与 Deny 一样按拒绝处理——放行 Ask 等于绕过用户写下的规则。
/// 多路径（rename 要同时动源与目标）时每一条都在同一个 ToolFacts 里，规则按「全都
/// 允许才算允许」判；任一条被拒就是拒绝
async fn authorize_paths(
    engine: &tokio::sync::Mutex<PermissionEngine>,
    paths: &[PathBuf],
    tool: &str,
) -> Result<(), FileReadError> {
    let display: Vec<PathBuf> = paths
        .iter()
        .map(|path| PathBuf::from(display_path(path)))
        .collect();
    let decision = engine.lock().await.check(&ToolFacts {
        name: tool,
        paths: &display,
        command: None,
        provider_verdict: None,
    });
    match decision {
        Decision::Allow { .. } => Ok(()),
        Decision::Ask {
            message, reason, ..
        }
        | Decision::Deny { message, reason } => {
            // 正文给调用方，结构化原因留痕：排查「预览为什么打不开」要看得到命中的是哪条规则
            tracing::warn!(tool = %tool, reason = ?reason, "文件操作被权限门拦下");
            Err(FileReadError::Denied(message))
        }
    }
}

async fn authorize(
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &Path,
    tool: &str,
) -> Result<(), FileReadError> {
    let paths = [path.to_path_buf()];
    authorize_paths(engine, &paths, tool).await
}

/// fs.write：按版本写。expected_version=None 只许新建；Some(v) 必须等于磁盘当前版本。
/// 成功与冲突都走正常返回（业务分支不用错误码），错误只留给越界/IO/鉴权
pub async fn fs_write_in(
    root: &Path,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
    content: &str,
    expected_version: Option<&str>,
) -> Result<FileWriteOutcome, FileReadError> {
    let target = resolve_write_target(root, path).await?;
    authorize(engine, &target, "write_file").await?;
    let current = tokio::fs::read(&target).await.ok();
    let current_version = current
        .as_ref()
        .map(|bytes| crate::agent::tools::file_facts::content_version(bytes));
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
    crate::agent::storage::write_atomic(&target, content.as_bytes())
        .map_err(|e| FileReadError::BadRequest(format!("写入失败：{e}")))?;
    Ok(FileWriteOutcome {
        version: Some(crate::agent::tools::file_facts::content_version(
            content.as_bytes(),
        )),
        conflict: None,
    })
}

// ─── fs.create / fs.rename / fs.delete：文件树写操作 ──────────────

/// fs.create（文件）：新建一个空文件。目标已存在就撞名（不覆盖），父目录不建
/// （只建这一层）。成功交回规范化后的绝对路径。
pub async fn fs_create_file_in(
    root: Option<&Path>,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
) -> Result<String, FileReadError> {
    let target = resolve_entry(root, path).await?;
    authorize(engine, &target, "write_file").await?;
    match tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .await
    {
        Ok(_) => Ok(display_path(&target)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(name_taken(&target)),
        Err(error) => Err(FileReadError::BadRequest(format!(
            "新建文件失败（{}）：{error}",
            display_path(&target)
        ))),
    }
}

/// fs.create（文件夹）：只建一层。父目录不存在就点名父目录——文件树的新建是在
/// 已有层级上多一个节点，不像 folders.create 那样把父级一起建出来
pub async fn fs_create_folder_in(
    root: Option<&Path>,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
) -> Result<String, FileReadError> {
    let target = resolve_entry(root, path).await?;
    authorize(engine, &target, "write_file").await?;
    match tokio::fs::create_dir(&target).await {
        Ok(()) => Ok(display_path(&target)),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(name_taken(&target)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let parent = target.parent().map(display_path).unwrap_or_default();
            Err(FileReadError::NotFound(format!("父目录 {parent}")))
        }
        Err(error) => Err(FileReadError::BadRequest(format!(
            "新建文件夹失败（{}）：{error}",
            display_path(&target)
        ))),
    }
}

/// fs.rename：移动或改名文件 / 文件夹。两条路径都必须绝对；目标已存在就撞名拒绝
/// （绝不覆盖）。同盘直接 rename 原子落位；跨盘先拷后删，落位同样不覆盖。
/// 交回 (旧路径, 新路径)，都规范化过（广播 fs.changed 要两条）。
pub async fn fs_rename_in(
    root: Option<&Path>,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
    new_path: &str,
) -> Result<(String, String), FileReadError> {
    let source = resolve_entry(root, path).await?;
    let target = resolve_entry(root, new_path).await?;
    authorize_paths(engine, &[source.clone(), target.clone()], "write_file").await?;
    let source_meta = tokio::fs::symlink_metadata(&source)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => FileReadError::NotFound(display_path(&source)),
            _ => {
                FileReadError::BadRequest(format!("读取失败（{}）：{error}", display_path(&source)))
            }
        })?;
    match tokio::fs::symlink_metadata(&target).await {
        Ok(_) => return Err(target_taken(&target)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(FileReadError::BadRequest(format!(
                "读取失败（{}）：{error}",
                display_path(&target)
            )));
        }
    }
    // 把文件夹移进它自己里面：系统 rename 会报一句难认的错，落盘前先点名
    if source_meta.is_dir()
        && let Some(target_parent) = target.parent()
        && wem_layout::contained_path(&source, target_parent).is_ok()
    {
        return Err(FileReadError::BadRequest(format!(
            "不能把文件夹移进它自己里面：{} → {}",
            display_path(&source),
            display_path(&target)
        )));
    }
    move_entry(&source, &target, source_meta.is_dir()).await?;
    Ok((display_path(&source), display_path(&target)))
}

/// fs.delete：把文件或文件夹（递归整棵树）送进系统回收站。根目录 / 盘符根 /
/// 用户主目录拒绝（见 refuse_protected_delete）。成功交回被删路径（规范化过）。
pub async fn fs_delete_in(
    root: Option<&Path>,
    engine: &tokio::sync::Mutex<PermissionEngine>,
    path: &str,
) -> Result<String, FileReadError> {
    let target = resolve_entry(root, path).await?;
    authorize(engine, &target, "write_file").await?;
    let meta = tokio::fs::symlink_metadata(&target)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => FileReadError::NotFound(display_path(&target)),
            _ => {
                FileReadError::BadRequest(format!("读取失败（{}）：{error}", display_path(&target)))
            }
        })?;
    refuse_protected_delete(&target).await?;
    let deleted = display_path(&target);
    let is_dir = meta.is_dir();
    tokio::task::spawn_blocking(move || {
        remove_entry(
            &target,
            |path| trash::delete(path),
            |path| {
                if is_dir {
                    std::fs::remove_dir_all(path)
                } else {
                    std::fs::remove_file(path)
                }
            },
        )
    })
    .await
    .map_err(|error| FileReadError::Internal(format!("删除任务异常退出：{error}")))??;
    Ok(deleted)
}

/// 一条待操作路径的落点：必须是绝对路径，只展开父目录（叶子可能是符号链接，
/// 也可能还不存在），文件名原样拼回去。父目录必须存在，不存在就点名它。
/// `root` 给定时词法先判一次、展开父目录后再判一次（符号链接指到 root 外面也拒）；
/// 同时拒绝把 root 自己当操作目标（删除 / 改名文件夹根不是文件树该做的事）。
async fn resolve_entry(root: Option<&Path>, path: &str) -> Result<PathBuf, FileReadError> {
    let raw = Path::new(path);
    if path.is_empty() || !raw.is_absolute() {
        return Err(FileReadError::BadRequest(format!("需要绝对路径：{path}")));
    }
    let canonical_root = match root {
        Some(root) => Some(tokio::fs::canonicalize(root).await.map_err(|error| {
            FileReadError::BadRequest(format!("文件夹不存在：{}（{error}）", display_path(root)))
        })?),
        None => None,
    };
    let requested = match &canonical_root {
        Some(root) => wem_layout::contained_path(root, raw).map_err(|error| {
            tracing::warn!(root = %root.display(), path = %path, %error, "fs 路径越界被拒");
            FileReadError::Denied(error)
        })?,
        None => wem_layout::resolve_path(Path::new(""), raw),
    };
    if let Some(root) = &canonical_root
        && same_path(&requested, root)
    {
        return Err(FileReadError::BadRequest(format!(
            "不能操作根目录：{}",
            display_path(root)
        )));
    }
    let Some(name) = requested.file_name() else {
        return Err(FileReadError::BadRequest(format!(
            "不能操作根目录：{}",
            display_path(&requested)
        )));
    };
    let parent = requested.parent().ok_or_else(|| {
        FileReadError::BadRequest(format!("不能操作根目录：{}", display_path(&requested)))
    })?;
    let parent = tokio::fs::canonicalize(parent)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => {
                FileReadError::NotFound(format!("父目录 {}", display_path(parent)))
            }
            _ => FileReadError::BadRequest(format!(
                "读取父目录失败（{}）：{error}",
                display_path(parent)
            )),
        })?;
    if let Some(root) = &canonical_root {
        wem_layout::contained_path(root, &parent).map_err(|error| {
            tracing::warn!(
                root = %root.display(),
                parent = %parent.display(),
                %error,
                "fs 路径展开后越界被拒"
            );
            FileReadError::Denied(error)
        })?;
    }
    Ok(parent.join(name))
}

/// 防误删的两处位置：「根目录 / 盘符根」与「用户主目录」（文件夹根本身在
/// resolve_entry 已拒）。删掉它们没有上级目录可还原：Windows 回收站本来就拒收
/// 根目录，退回直接删除时更会毁掉整机数据
async fn refuse_protected_delete(target: &Path) -> Result<(), FileReadError> {
    let canonical = tokio::fs::canonicalize(target)
        .await
        .unwrap_or_else(|_| target.to_path_buf());
    if canonical.parent().is_none() {
        return Err(FileReadError::BadRequest(format!(
            "不能删除根目录：{}",
            display_path(&canonical)
        )));
    }
    if let Some(home) = home_dir() {
        let home = tokio::fs::canonicalize(&home).await.unwrap_or(home);
        if same_path(&canonical, &home) {
            return Err(FileReadError::BadRequest(format!(
                "不能删除用户主目录：{}",
                display_path(&canonical)
            )));
        }
    }
    Ok(())
}

/// 送进系统回收站；回收站不可用（CI 容器、没有桌面会话的 Linux）退回直接删除。
/// 两条路都失败才报错，文案写明两边各报了什么
fn remove_entry(
    target: &Path,
    trash: impl FnOnce(&Path) -> Result<(), trash::Error>,
    hard_delete: impl FnOnce(&Path) -> std::io::Result<()>,
) -> Result<(), FileReadError> {
    match trash(target) {
        Ok(()) => Ok(()),
        Err(trash_error) => {
            tracing::warn!(
                path = %target.display(),
                %trash_error,
                "回收站不可用，退回直接删除"
            );
            hard_delete(target).map_err(|direct_error| {
                FileReadError::Internal(format!(
                    "删除失败（{}）：回收站不可用（{trash_error}），直接删除也失败（{direct_error}）",
                    display_path(target)
                ))
            })
        }
    }
}

/// 把条目挪到 target：同盘直接 rename 原子落位；跨盘先拷后删，拷好的暂存落位时
/// 目标已存在就拒（不覆盖），落位成功再删源，删源失败回滚目标
fn move_entry_sync(source: &Path, target: &Path, is_dir: bool) -> std::io::Result<()> {
    match std::fs::rename(source, target) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            move_across_devices(source, target, is_dir)
        }
        Err(error) => Err(error),
    }
}

async fn move_entry(source: &Path, target: &Path, is_dir: bool) -> Result<(), FileReadError> {
    let source = source.to_path_buf();
    let target = target.to_path_buf();
    let from = display_path(&source);
    let to = display_path(&target);
    let result = tokio::task::spawn_blocking(move || move_entry_sync(&source, &target, is_dir))
        .await
        .map_err(|error| FileReadError::Internal(format!("移动任务异常退出：{error}")))?;
    result.map_err(|error| match error.kind() {
        std::io::ErrorKind::AlreadyExists => {
            FileReadError::AlreadyExists(format!("目标已经存在，不覆盖：{to}"))
        }
        _ => FileReadError::BadRequest(format!("移动失败：{from} → {to}：{error}")),
    })
}

/// 跨盘：拷进目标目录里的临时文件，再不可覆盖地落位并删源。删源失败回滚目标，
/// 错误文案写明两处状态（同 wem-knowledge 的 move_file_with 那套约束）
fn move_across_devices(source: &Path, target: &Path, is_dir: bool) -> std::io::Result<()> {
    let directory = target.parent().unwrap_or_else(|| Path::new("."));
    if is_dir {
        let staged = tempfile::Builder::new()
            .prefix(".wem-rename-")
            .tempdir_in(directory)?;
        copy_dir_contents(source, staged.path())?;
        let staged_path = staged.keep();
        if let Err(error) = land_directory(&staged_path, target) {
            let _ = std::fs::remove_dir_all(&staged_path);
            return Err(error);
        }
    } else {
        let temp = copy_file_to_temp(source, directory)?;
        land_file(temp, target)?;
    }
    match remove_source(source, is_dir) {
        Ok(()) => Ok(()),
        Err(error) => Err(rollback_move(source, target, is_dir, error)),
    }
}

fn copy_file_to_temp(source: &Path, directory: &Path) -> std::io::Result<tempfile::NamedTempFile> {
    let mut temp = tempfile::Builder::new()
        .prefix(".wem-rename-")
        .tempfile_in(directory)?;
    let mut input = std::fs::File::open(source)?;
    std::io::copy(&mut input, temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

/// 落位已拷好的临时文件：persist_noclobber 目标已存在就失败（不覆盖），
/// 临时文件随 PersistError 一起删掉
fn land_file(temp: tempfile::NamedTempFile, target: &Path) -> std::io::Result<()> {
    temp.persist_noclobber(target).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("目标已经存在，不覆盖：{}", target.display()),
            )
        } else {
            error.error
        }
    })?;
    Ok(())
}

fn land_directory(staged: &Path, target: &Path) -> std::io::Result<()> {
    if std::fs::symlink_metadata(target).is_ok() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            format!("目标已经存在，不覆盖：{}", target.display()),
        ));
    }
    std::fs::rename(staged, target)
}

fn copy_dir_contents(source: &Path, destination: &Path) -> std::io::Result<()> {
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let from = entry.path();
        let to = destination.join(entry.file_name());
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            std::fs::create_dir(&to)?;
            copy_dir_contents(&from, &to)?;
        } else if file_type.is_file() {
            std::fs::copy(&from, &to)?;
        } else {
            return Err(std::io::Error::other(format!(
                "跨盘移动不支持符号链接或特殊文件：{}",
                from.display()
            )));
        }
    }
    Ok(())
}

fn remove_source(source: &Path, is_dir: bool) -> std::io::Result<()> {
    if is_dir {
        std::fs::remove_dir_all(source)
    } else {
        std::fs::remove_file(source)
    }
}

fn rollback_move(
    source: &Path,
    target: &Path,
    is_dir: bool,
    error: std::io::Error,
) -> std::io::Error {
    match remove_source(target, is_dir) {
        Ok(()) => std::io::Error::other(format!(
            "源删不掉，没移成；源还在 {}，目标已拆掉，没留副本：{error}",
            source.display()
        )),
        Err(rollback) => std::io::Error::other(format!(
            "源 {} 没删掉（{error}），刚落位的 {} 也没拆掉（{rollback}），两处各有一份",
            source.display(),
            target.display()
        )),
    }
}

fn name_taken(path: &Path) -> FileReadError {
    FileReadError::AlreadyExists(format!("已经存在：{}", display_path(path)))
}

fn target_taken(path: &Path) -> FileReadError {
    FileReadError::AlreadyExists(format!("目标已经存在：{}", display_path(path)))
}

/// Windows 的路径不分大小写：规范化后的路径可能一边是磁盘上的写法、
/// 一边是用户输入的写法，前缀比较按平台语义来
fn same_path(a: &Path, b: &Path) -> bool {
    let a = wem_layout::strip_verbatim(a);
    let b = wem_layout::strip_verbatim(b);
    #[cfg(windows)]
    {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        a == b
    }
}

/// 二进制文件的内容视图：只给标记与真实大小，正文空
fn binary_view(path: String, version: String, size_bytes: u64) -> FileReadResult {
    FileReadResult {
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
                matches!(error, FileReadError::Denied(_)),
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

    // ─── fs.read 的 version：编辑器的 baseVersion ──────────────

    /// 同一个文件读两次 version 相同（客户端拿它当 baseVersion，绝不能抖）
    #[tokio::test]
    async fn fs_read_version_is_stable_for_the_same_file() {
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
            crate::agent::tools::file_facts::content_version(full.as_bytes()),
            "version 必须是完整字节的哈希，不是截断后那段的"
        );
    }

    // ─── fs.create / fs.rename / fs.delete：文件树写操作 ────────

    /// 建文件 / 建文件夹 / 撞名 / 父目录缺失：空文件、只建一层、绝不覆盖
    #[tokio::test]
    async fn fs_create_makes_one_entry_and_refuses_names_and_missing_parents() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let root = tokio::fs::canonicalize(dir.path()).await.unwrap();
        let engine = write_engine(dir.path());

        let file = root.join("a.txt");
        let created = fs_create_file_in(Some(&root), &engine, &file.to_string_lossy())
            .await
            .expect("建文件");
        assert_eq!(created, display_path(&file));
        assert_eq!(
            std::fs::metadata(&file).expect("文件在盘上").len(),
            0,
            "新建的是空文件"
        );

        let file_error = fs_create_file_in(Some(&root), &engine, &file.to_string_lossy())
            .await
            .expect_err("已存在的文件不能覆盖");
        assert!(
            matches!(file_error, FileReadError::AlreadyExists(_)),
            "{file_error}"
        );
        let folder_on_file = fs_create_folder_in(Some(&root), &engine, &file.to_string_lossy())
            .await
            .expect_err("同名文件夹也撞名");
        assert!(
            matches!(folder_on_file, FileReadError::AlreadyExists(_)),
            "{folder_on_file}"
        );

        let folder = root.join("sub");
        let created = fs_create_folder_in(Some(&root), &engine, &folder.to_string_lossy())
            .await
            .expect("建文件夹");
        assert_eq!(created, display_path(&folder));
        assert!(folder.is_dir());
        let folder_error = fs_create_folder_in(Some(&root), &engine, &folder.to_string_lossy())
            .await
            .expect_err("已存在的文件夹撞名");
        assert!(
            matches!(folder_error, FileReadError::AlreadyExists(_)),
            "{folder_error}"
        );

        // 父目录不存在：不 create_dir_all，点名缺的那一级
        let nested = root.join("missing").join("deep").join("x.txt");
        let error = fs_create_file_in(Some(&root), &engine, &nested.to_string_lossy())
            .await
            .expect_err("父目录不存在");
        assert!(matches!(error, FileReadError::NotFound(_)), "{error}");
        assert!(error.to_string().contains("父目录"), "{error}");
        assert!(error.to_string().contains("missing"), "{error}");
        let deep_folder = root.join("missing").join("deep");
        let error = fs_create_folder_in(Some(&root), &engine, &deep_folder.to_string_lossy())
            .await
            .expect_err("多层不会一起建");
        assert!(matches!(error, FileReadError::NotFound(_)), "{error}");
        assert!(!root.join("missing").exists());

        let relative = fs_create_file_in(Some(&root), &engine, "rel.txt")
            .await
            .expect_err("必须绝对路径");
        assert!(
            matches!(relative, FileReadError::BadRequest(_)),
            "{relative}"
        );
    }

    /// 改名与移动：跨目录、整棵文件夹树；目标已存在拒绝不覆盖；越界拒绝
    #[tokio::test]
    async fn fs_rename_moves_across_directories_and_never_overwrites_the_target() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let root = tokio::fs::canonicalize(dir.path()).await.unwrap();
        let engine = write_engine(dir.path());
        std::fs::write(root.join("a.txt"), "A").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("b.txt"), "B").unwrap();

        let target = root.join("sub").join("a2.txt");
        let (old, new) = fs_rename_in(
            Some(&root),
            &engine,
            &root.join("a.txt").to_string_lossy(),
            &target.to_string_lossy(),
        )
        .await
        .expect("跨目录移动");
        assert_eq!(old, display_path(&root.join("a.txt")));
        assert_eq!(new, display_path(&target));
        assert!(!root.join("a.txt").exists());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "A");

        let error = fs_rename_in(
            Some(&root),
            &engine,
            &target.to_string_lossy(),
            &root.join("b.txt").to_string_lossy(),
        )
        .await
        .expect_err("目标存在必须拒");
        assert!(matches!(error, FileReadError::AlreadyExists(_)), "{error}");
        assert_eq!(
            std::fs::read_to_string(root.join("b.txt")).unwrap(),
            "B",
            "不覆盖目标"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "A", "源还在原处");

        std::fs::create_dir(root.join("tree")).unwrap();
        std::fs::write(root.join("tree").join("child.txt"), "C").unwrap();
        let moved = root.join("sub").join("tree2");
        fs_rename_in(
            Some(&root),
            &engine,
            &root.join("tree").to_string_lossy(),
            &moved.to_string_lossy(),
        )
        .await
        .expect("文件夹移动");
        assert!(!root.join("tree").exists());
        assert_eq!(
            std::fs::read_to_string(moved.join("child.txt")).unwrap(),
            "C"
        );

        let outside = tempfile::tempdir().expect("系统临时目录不可用");
        let escaped = outside.path().join("逃出去.txt");
        let error = fs_rename_in(
            Some(&root),
            &engine,
            &target.to_string_lossy(),
            &escaped.to_string_lossy(),
        )
        .await
        .expect_err("越界必须拒");
        assert!(matches!(error, FileReadError::Denied(_)), "{error}");
        assert!(!escaped.exists());
        assert!(target.exists());

        let into_self = moved.join("inner");
        let error = fs_rename_in(
            Some(&root),
            &engine,
            &moved.to_string_lossy(),
            &into_self.to_string_lossy(),
        )
        .await
        .expect_err("不能移进自己");
        assert!(matches!(error, FileReadError::BadRequest(_)), "{error}");
        assert!(moved.is_dir());

        // 不带允许范围时只认绝对路径：跨目录、跨出原父目录都照走
        let free = outside.path().join("b.txt");
        fs_rename_in(
            None,
            &engine,
            &root.join("b.txt").to_string_lossy(),
            &free.to_string_lossy(),
        )
        .await
        .expect("无 folder 时按绝对路径移动");
        assert_eq!(std::fs::read_to_string(&free).unwrap(), "B");
    }

    /// 删除：进系统回收站（回收站不可用时退回硬删），路径最终不在原处；
    /// 文件夹整棵树一起走
    #[tokio::test]
    async fn fs_delete_removes_a_file_and_a_whole_folder_tree() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let root = tokio::fs::canonicalize(dir.path()).await.unwrap();
        let engine = write_engine(dir.path());
        let file = root.join("a.txt");
        std::fs::write(&file, "A").unwrap();
        let deleted = fs_delete_in(Some(&root), &engine, &file.to_string_lossy())
            .await
            .expect("删除文件");
        assert_eq!(deleted, display_path(&file));
        assert!(!file.exists(), "删除后路径不在原处");

        let tree = root.join("tree");
        std::fs::create_dir_all(tree.join("inner")).unwrap();
        std::fs::write(tree.join("inner").join("child.txt"), "C").unwrap();
        fs_delete_in(Some(&root), &engine, &tree.to_string_lossy())
            .await
            .expect("删除文件夹");
        assert!(!tree.exists(), "整棵树一起走");
    }

    /// 回收站不可用时退回直接删除（CI 容器）；两条都失败才报错，文案两边都写
    #[tokio::test]
    async fn remove_entry_falls_back_to_direct_delete_only_when_trash_is_unavailable() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "A").unwrap();

        let called = std::cell::Cell::new(false);
        remove_entry(
            &file,
            |path| {
                called.set(true);
                assert_eq!(path, file);
                Ok(())
            },
            |_| panic!("回收站成功时不该再直接删"),
        )
        .expect("回收站成功");
        assert!(called.get());

        remove_entry(
            &file,
            |_| {
                Err(trash::Error::Unknown {
                    description: "没有回收站".into(),
                })
            },
            |path| std::fs::remove_file(path),
        )
        .expect("回收站不可用时退回直接删除");
        assert!(!file.exists(), "硬删分支把文件删掉了");

        let error = remove_entry(
            &dir.path().join("missing"),
            |_| {
                Err(trash::Error::Unknown {
                    description: "没有回收站".into(),
                })
            },
            |_| Err(std::io::Error::other("被占用")),
        )
        .expect_err("两条都失败要报错");
        assert!(matches!(error, FileReadError::Internal(_)), "{error}");
        assert!(error.to_string().contains("回收站不可用"), "{error}");
        assert!(error.to_string().contains("被占用"), "{error}");
    }

    /// 根目录 / 盘符根 / 用户主目录 / 文件夹根拒绝点名
    #[tokio::test]
    async fn fs_delete_refuses_roots_the_home_directory_and_the_folder_root() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let root = tokio::fs::canonicalize(dir.path()).await.unwrap();
        let engine = write_engine(dir.path());

        let error = fs_delete_in(Some(&root), &engine, &root.to_string_lossy())
            .await
            .expect_err("文件夹根不能删");
        assert!(matches!(error, FileReadError::BadRequest(_)), "{error}");
        assert!(error.to_string().contains("根目录"), "{error}");
        assert!(root.is_dir());

        let fs_root = root.ancestors().last().expect("根总在");
        let error = fs_delete_in(None, &engine, &fs_root.to_string_lossy())
            .await
            .expect_err("根不能删");
        assert!(matches!(error, FileReadError::BadRequest(_)), "{error}");
        assert!(error.to_string().contains("根目录"), "{error}");

        if let Some(home) = home_dir()
            && home.exists()
        {
            let canonical_home = tokio::fs::canonicalize(&home).await.unwrap();
            let error = refuse_protected_delete(&canonical_home)
                .await
                .expect_err("主目录不能删");
            assert!(matches!(error, FileReadError::BadRequest(_)), "{error}");
            assert!(error.to_string().contains("主目录"), "{error}");
        }
    }

    /// 权限门的 Ask 与 Deny 都拒：文件树写操作没有审批窗口，Ask 也不放行
    #[tokio::test]
    async fn write_operations_refuse_when_the_permission_gate_answers_ask_or_deny() {
        use crate::agent::permission::{PermissionConfig, PermissionEngine, RuleSet, RuleSource};

        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let root = tokio::fs::canonicalize(dir.path()).await.unwrap();
        let target = root.join("a.txt");

        let ask_config = PermissionConfig {
            ask: vec!["write_file".to_string()],
            ..Default::default()
        };
        let ask_engine = tokio::sync::Mutex::new(PermissionEngine::from_parts(
            RuleSet::from_rules(ask_config.to_rules(RuleSource::Folder)),
            &root,
            Vec::new(),
            false,
        ));
        let error = fs_create_file_in(Some(&root), &ask_engine, &target.to_string_lossy())
            .await
            .expect_err("Ask 与 Deny 一样按拒绝处理");
        assert!(matches!(error, FileReadError::Denied(_)), "{error}");
        assert!(!target.exists(), "被拒时不建文件");

        let deny_config = PermissionConfig {
            deny: vec!["write_file".to_string()],
            ..Default::default()
        };
        let deny_engine = tokio::sync::Mutex::new(PermissionEngine::from_parts(
            RuleSet::from_rules(deny_config.to_rules(RuleSource::Folder)),
            &root,
            Vec::new(),
            false,
        ));
        std::fs::write(&target, "旧内容").unwrap();
        let dest = root.join("b.txt");
        let rename = fs_rename_in(
            Some(&root),
            &deny_engine,
            &target.to_string_lossy(),
            &dest.to_string_lossy(),
        )
        .await
        .expect_err("deny 规则拒绝改名");
        assert!(matches!(rename, FileReadError::Denied(_)), "{rename}");
        assert!(target.exists() && !dest.exists(), "被拒时两边都不动");

        let delete = fs_delete_in(Some(&root), &deny_engine, &target.to_string_lossy())
            .await
            .expect_err("deny 规则拒绝删除");
        assert!(matches!(delete, FileReadError::Denied(_)), "{delete}");
        assert!(target.exists(), "被拒时不删");
    }

    /// 跨盘落位：先拷进临时文件，目标已存在就拒（不覆盖）；文件夹整棵树拷进暂存
    #[tokio::test]
    async fn staged_copy_lands_without_overwriting_an_existing_target() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let source = dir.path().join("src.txt");
        std::fs::write(&source, "new").unwrap();
        let target = dir.path().join("dst.txt");
        std::fs::write(&target, "old").unwrap();

        let temp = copy_file_to_temp(&source, dir.path()).expect("拷进临时文件");
        let refused = land_file(temp, &target).expect_err("目标存在不许覆盖");
        assert_eq!(
            refused.kind(),
            std::io::ErrorKind::AlreadyExists,
            "{refused}"
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "old",
            "目标内容没动"
        );

        std::fs::remove_file(&target).unwrap();
        let temp = copy_file_to_temp(&source, dir.path()).expect("拷进临时文件");
        land_file(temp, &target).expect("目标不在时落位");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");

        let tree = dir.path().join("tree");
        std::fs::create_dir_all(tree.join("sub")).unwrap();
        std::fs::write(tree.join("sub").join("child.txt"), "C").unwrap();
        let staged = tempfile::tempdir().expect("系统临时目录不可用");
        copy_dir_contents(&tree, staged.path()).expect("递归拷");
        assert_eq!(
            std::fs::read_to_string(staged.path().join("sub").join("child.txt")).unwrap(),
            "C"
        );
    }
}
