//! 工作目录的文件树：列目录、读文件、写回，以及新建 / 改名 / 删除与变更通知。
//!
//! `fs.list` / `fs.read` / `fs.write` 是桌面端文件树与代码预览的数据源。条目要带
//! 大小与修改时间（列表右侧那两列），以及「被上限截断了」这个事实——大目录、
//! 大文件都不能一次全给。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

// ─── 文件树（fs.list / fs.read / fs.write / fs.create / fs.rename / fs.delete）──

/// fs.list 的一项。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DirectoryEntryView {
    pub name: String,
    /// 绝对路径：客户端后续的 fs.read 直接把它回传
    pub path: String,
    pub is_directory: bool,
    /// 文件大小（字节）。目录为 None——各文件系统的「目录大小」没有可比含义
    pub size_bytes: Option<u64>,
    /// 修改时间（RFC3339）。读不到（权限、文件系统不支持）就是 None，不编一个
    pub modified_at: Option<String>,
}

/// fs.list 的返回。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DirectoryListingView {
    pub entries: Vec<DirectoryEntryView>,
    /// 这一页之后还有条目：客户端凭它继续拉下一页（offset += entries.len()）。
    /// 顺序按名字稳定，翻页不漏也不重
    pub has_more: bool,
}

/// fs.read 的返回。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FileContentView {
    pub path: String,
    /// 磁盘完整字节的内容版本（blake3 十六进制）：编辑器的 baseVersion。
    /// 它不随截断变化——截不截都是整份文件的哈希
    pub version: String,
    /// 文件总大小（字节）：截断时前端据此显示「已截断，打开全部」
    pub size_bytes: u64,
    /// 二进制文件不给正文，只给这个标记（正文为空串，不做转码：认不出的字节按二进制处理）
    pub is_binary: bool,
    /// 正文；二进制时为空串，被截断时是前面那一段
    pub content: String,
    /// 内容没给全（超字节上限或行上限）
    pub truncated: bool,
    /// 这次实际给出的字节数
    pub returned_bytes: u64,
}

/// fs.write 的返回：成功与冲突都走正常返回（写成 / 版本冲突是业务分支，不是
/// 异常）；错误只留给越界、IO 失败、鉴权
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FileWriteOutcome {
    /// 写成了：新版本（内容哈希串）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// 版本不符，或 expected_version 为 null 而文件已存在：磁盘上那一份的现状
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<FileWriteConflictView>,
}

/// 冲突时把磁盘现状交回去，客户端据此刷新编辑器，不必再读一次
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FileWriteConflictView {
    /// 磁盘当前版本的哈希串；文件不存在时为 null
    pub current_version: Option<String>,
    /// 磁盘当前内容（不存在时空串）
    pub content: String,
}

/// fs.create 与 fs.rename 的返回：操作完成后那个条目的绝对路径（规范化过）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FsPathView {
    pub path: String,
}

/// fs.changed 的 kind：经 RPC 做的三种改动。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum FsChangeKind {
    Created,
    Renamed,
    Deleted,
}

/// fs.changed 的参数，广播给所有连接。只报经 fs.create / fs.rename / fs.delete
/// 做的改动；不监听磁盘，外部改动由客户端刷新树时自己发现。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FsChangeNotification {
    /// 变更后的路径；删除时是被删的那个路径
    pub path: String,
    pub kind: FsChangeKind,
    /// 只有 renamed 才带：变更前的路径
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub old_path: Option<String>,
}
