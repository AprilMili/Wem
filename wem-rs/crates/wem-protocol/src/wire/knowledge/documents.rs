//! documents.* 的形状：文档清单里的一篇与一篇文档的快照。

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
}
