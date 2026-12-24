//! documents.* 的形状：文档清单里的一篇、一篇文档的快照，和不在知识库里的单文件文档。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::tree::DocTreeView;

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

/// 文档树里的一个文件夹：相对工作空间根，用斜杠分隔。可以是空的。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct FolderSummary {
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

/// documents.list 的返回：工作空间里的文档清单。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DocumentList {
    pub documents: Vec<DocumentSummary>,
    /// 工作空间里的全部文件夹，含空目录，按路径排。
    pub folders: Vec<FolderSummary>,
}

/// documents.open_file 的参数：一个 `.wemd` 文件的路径。不在任何知识库里也行。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DocumentsOpenFileParams {
    pub path: String,
}

/// documents.save_file 的参数：写回哪个文件，这一版的树，和调用方读到的版本号。
/// 版本号必带：单文件没有知识库的索引和锁，版本核对是它唯一挡住静默覆盖的关口
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct DocumentsSaveFileParams {
    pub path: String,
    pub document: DocTreeView,
    /// 调用方读到的版本号。文件此后被别人改过，保存就被拒绝。
    pub version: String,
}

/// documents.collect 的参数：收进哪个工作空间的哪个文件夹，从哪个文件收。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DocumentsCollectParams {
    pub workspace: String,
    /// 收进哪个文件夹，相对工作空间根。不给就是根。
    #[serde(default)]
    pub folder: String,
    /// 这个 `.wemd` 文件现在在哪儿。收录把它移进工作空间。
    pub path: String,
}
