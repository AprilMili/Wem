//! blocks.* 的形状：检索命中、取块、块与 Markdown 的换算。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::tree::BlockNodeView;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct SearchHitView {
    pub block_id: String,
    pub doc_id: String,
    pub body: String,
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
