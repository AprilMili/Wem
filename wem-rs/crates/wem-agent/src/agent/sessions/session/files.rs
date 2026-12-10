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

use wem_agent_core::agent::permission::{Decision, ToolFacts};

use crate::agent::sessions::{
    DirectoryEntry, DirectoryListing, FileEntry, FileStat, FileView, FileViewError,
};
use crate::repo::agent_repo::main_agent_key;

use super::state::Session;

/// 扫描余量：先排序再截断（目录排前面），扫「额度 × 2」条——目录即使排在
/// readdir 顺序靠后，也不至于整组被截断丢掉
const SCAN_MARGIN: usize = 2;
/// @ 文件候选一层最多回这么多条（与桌面端 fs:readdir 对齐）
const READDIR_RETURN_LIMIT: usize = 200;
/// fs.list 一层最多回这么多条：文件树翻页，不塞一个几万条的帧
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
        let root = self.working_root().await?;
        let requested = if path.is_empty() {
            root.clone()
        } else {
            wem_layout::contained_path(&root, Path::new(path)).map_err(FileViewError::Denied)?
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
        wem_layout::contained_path(&root, &resolved).map_err(FileViewError::Denied)?;
        Ok(resolved)
    }

    /// 权限门：与 read_file 工具同一个引擎、同一条判定（deny/ask 规则 + 危险路径）。
    ///
    /// 只读预览没有审批窗口，Ask 与 Deny 一样按拒绝处理——放行 Ask 等于绕过用户
    /// 写下的规则；要看这些文件，用户改规则或直接用会话里的读工具
    async fn authorize_read(&self, path: &Path) -> Result<(), FileViewError> {
        let permission = self.runtime().lock().await.permission.clone();
        let paths = [PathBuf::from(display_path(path))];
        let decision = permission.lock().await.check(&ToolFacts {
            name: "read_file",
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

    /// 读一层目录：目录在前、同组按名排序，超过 limit 的部分丢掉并告知。
    /// 类型用 metadata（跟随符号链接）：链接指向目录就该显示成目录
    async fn read_dir_layer(
        base: &Path,
        skip_hidden: bool,
        limit: usize,
    ) -> Result<(Vec<DirItem>, bool), FileViewError> {
        let mut entries = tokio::fs::read_dir(base)
            .await
            .map_err(|e| FileViewError::BadRequest(format!("读取目录失败：{e}")))?;
        let mut items = Vec::new();
        loop {
            let entry = match entries.next_entry().await {
                Ok(entry) => entry,
                // 读目录中途出错要报出来：当成「读完了」会返回半份列表
                Err(error) => {
                    return Err(FileViewError::BadRequest(format!("读取目录失败：{error}")));
                }
            };
            let Some(entry) = entry else { break };
            let name = entry.file_name().to_string_lossy().into_owned();
            if skip_hidden && name.starts_with('.') {
                continue;
            }
            // 单条读不到（刚被删、没权限）就跳过：整层因此失败等于一个坏项拖垮目录
            let Ok(meta) = tokio::fs::metadata(entry.path()).await else {
                continue;
            };
            items.push(DirItem {
                name,
                path: entry.path(),
                meta,
            });
            // 多扫出一倍再排序截断：既判得出「后面还有」，也不被 readdir 顺序骗
            if items.len() > limit * SCAN_MARGIN {
                break;
            }
        }
        // 先排序再截断（目录在前，同组按名排序——与桌面端一致）。
        // 先截后排只对任意子集成立：目录多时截断发生在 readdir 顺序里，
        // 排在后面的文件整组被漏掉
        items.sort_by(|a, b| {
            b.meta
                .is_dir()
                .cmp(&a.meta.is_dir())
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });
        let truncated = items.len() > limit;
        items.truncate(limit);
        Ok((items, truncated))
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
        let (items, _) = Session::read_dir_layer(&base, true, READDIR_RETURN_LIMIT)
            .await
            .map_err(|error| error.to_string())?;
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

    /// fs.list：一层目录的内容。空字符串 = 工作目录本身
    pub async fn fs_list(&self, path: &str) -> Result<DirectoryListing, FileViewError> {
        let base = self.resolve_within(path).await?;
        self.authorize_read(&base).await?;
        if !tokio::fs::metadata(&base)
            .await
            .map_err(|e| FileViewError::BadRequest(format!("读取失败：{e}")))?
            .is_dir()
        {
            return Err(FileViewError::BadRequest(
                "不是一个目录：文件用 fs.read".to_string(),
            ));
        }
        let (items, truncated) = Session::read_dir_layer(&base, false, LIST_LIMIT).await?;
        Ok(DirectoryListing {
            entries: items
                .into_iter()
                .map(|item| DirectoryEntry {
                    name: item.name,
                    path: display_path(&item.path),
                    is_directory: item.meta.is_dir(),
                    // 各文件系统的「目录大小」没有可比含义：不报就写 None
                    size_bytes: (!item.meta.is_dir()).then(|| item.meta.len()),
                    modified_at: rfc3339(item.meta.modified().ok()),
                })
                .collect(),
            truncated,
        })
    }

    /// fs.read：文件内容视图。二进制只给标记，超上限给截断标记 + 真实大小
    pub async fn fs_read(&self, path: &str) -> Result<FileView, FileViewError> {
        let target = self.resolve_within(path).await?;
        self.authorize_read(&target).await?;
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

        // 只读开头这一段：整个文件可能几个 G，预览要多少读多少
        let mut head = Vec::new();
        {
            let file = tokio::fs::File::open(&target)
                .await
                .map_err(|e| FileViewError::BadRequest(format!("读取失败：{e}")))?;
            file.take(READ_MAX_BYTES as u64 + 4)
                .read_to_end(&mut head)
                .await
                .map_err(|e| FileViewError::BadRequest(format!("读取失败：{e}")))?;
        }
        // 二进制：开头有 NUL，或者中途有真非法的 UTF-8 字节（不是被我们截断的那种）
        if head[..head.len().min(BINARY_SNIFF_BYTES)].contains(&0) {
            return Ok(binary_view(path, size_bytes));
        }
        let mut content = match String::from_utf8(head) {
            Ok(text) => text,
            Err(error) if error.utf8_error().error_len().is_some() => {
                return Ok(binary_view(path, size_bytes));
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
            size_bytes,
            is_binary: false,
            truncated: returned_bytes < size_bytes,
            content,
            returned_bytes,
        })
    }

    /// fs.stat：存在性、大小、修改时间、是文件还是目录
    pub async fn fs_stat(&self, path: &str) -> Result<FileStat, FileViewError> {
        let target = self.resolve_within(path).await?;
        self.authorize_read(&target).await?;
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
}

/// 二进制文件的内容视图：只给标记与真实大小，正文空
fn binary_view(path: String, size_bytes: u64) -> FileView {
    FileView {
        path,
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
