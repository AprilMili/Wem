//! 接口上传的形状：工作空间、列文档、打开文档、搜索命中、取块、放资源、块与 Markdown 的换算。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::{BlockNodeView, DocTreeView};

/// 一个打开着的工作空间：一个文件夹，加它的 .wem 目录。
///
/// id 是 daemon 给这个工作空间发的句柄，下面的方法都带着它。不带文件夹的完整路径，
/// 因为路径在 Windows 上有大小写、分隔符、长路径前缀几种写法，同一个文件夹能写出
/// 几个不同的串。root 是规范之后的路径，给界面显示用。句柄只在这一个 daemon 进程里有效。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WorkspaceInfoView {
    pub id: String,
    pub root: String,
    /// 文件夹的名字，界面上的工作空间列表用它。
    pub name: String,
}

/// workspaces.open 的参数：一个已经存在的文件夹。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WorkspacesOpenParams {
    pub path: String,
}

/// workspaces.open 的返回。这个文件夹已经打开过时，交回的是原来那个句柄。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WorkspacesOpenResult {
    pub workspace: WorkspaceInfoView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WorkspacesListResult {
    pub workspaces: Vec<WorkspaceInfoView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DocumentSummary {
    pub doc_id: String,
    pub title: String,
    /// 在工作空间的哪个文件夹里，相对工作空间根，用斜杠分隔。在根上的是空串。
    pub folder: String,
    /// 这篇文档的包在工作空间里的相对路径（`.wemd` 文件，斜杠分隔）。
    /// 客户端拿它直接定位文件，不必再用标题反向推文件名
    pub path: String,
}

/// 打开一篇文档，或者改完它之后拿到的：整棵树，和这一版的版本号。
///
/// 知识库的工作空间交回的也是它，线上和内部是同一个类型。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DocumentSnapshot {
    pub document: DocTreeView,
    /// 这一版的版本号，是这一版正文的哈希。再改这篇文档的时候带上它，
    /// 文档此后被别人改过就会被拒绝。
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SearchHitView {
    pub block_id: String,
    pub doc_id: String,
    pub body: String,
}

/// documents.list 的返回：工作空间里的文档清单。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DocumentList {
    pub documents: Vec<DocumentSummary>,
}

/// blocks.search 的返回：命中的块，带回正文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct BlockSearchView {
    pub hits: Vec<SearchHitView>,
}

/// blocks.lookup 的一项：一个块，和它在哪篇文档里。找不到的块，doc_id、doc_title 和 block
/// 都是 null。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BlockLookupView {
    pub block_id: String,
    pub doc_id: Option<String>,
    pub doc_title: Option<String>,
    /// 这个块本身，连子块一起。
    pub block: Option<BlockNodeView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct BlocksLookupParams {
    pub workspace: String,
    pub block_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BlocksLookupResult {
    /// 和传入的 ID 一一对应，顺序相同。
    pub blocks: Vec<BlockLookupView>,
}

/// assets.put 的参数。data 是资源的字节写成 base64；mime 可以不给，扩展名从内容的
/// 前几个字节认。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AssetsPutParams {
    pub workspace: String,
    pub doc_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub mime: Option<String>,
    pub data: String,
}

/// assets.put 的返回。资源不进正文，所以快照的版本号和放进之前一样。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AssetsPutResult {
    pub snapshot: DocumentSnapshot,
    /// 资源的 ID，32 个小写十六进制字符，图片块的 ref 填它。
    pub asset_id: String,
}

/// blocks.to_markdown 的参数：几个块，连子块。换算不碰文档，所以不带工作空间的句柄。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BlocksToMarkdownParams {
    pub blocks: Vec<BlockNodeView>,
}

/// blocks.to_markdown 的返回：一段 Markdown，块之间空一行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct BlocksToMarkdownResult {
    pub markdown: String,
}

/// blocks.from_markdown 的参数：一段 Markdown。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct BlocksFromMarkdownParams {
    pub markdown: String,
}

/// blocks.from_markdown 的返回：块序列，ID 都是新的。解析出来的树不合规时整个请求拒绝。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct BlocksFromMarkdownResult {
    pub blocks: Vec<BlockNodeView>,
}
