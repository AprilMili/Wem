//! 知识库的投影：文档块树、文档清单、检索命中、块查询与资源写入结果。
//!
//! 知识库交回的都是它自己那一份（工作空间和用例返回的是自有值），这里直接收下，
//! 不用为整棵树复制一遍。

use wem_protocol::wire::knowledge::{
    AssetsPutResult, BlockLookupView, BlockNodeView, DocTreeView, DocumentSnapshot,
    DocumentSummary, SearchHitView,
};

/// 一篇文档的块树 → 线上的树，连子块一层层搬。
fn doc_tree_view(tree: wem_knowledge::tree::DocTree) -> DocTreeView {
    let wem_knowledge::tree::DocTree {
        id,
        title,
        props,
        children,
    } = tree;
    DocTreeView {
        id,
        // 根的类型是文件格式里的常数，不是树里的数据
        block_type: wem_knowledge::tree::DocTree::KIND.to_string(),
        title,
        props,
        children: children.into_iter().map(block_node_view).collect(),
    }
}

/// 一个块 → 线上的块：五个字段一一对应，子块跟着走
pub(crate) fn block_node_view(node: wem_knowledge::tree::BlockNode) -> BlockNodeView {
    let wem_knowledge::tree::BlockNode {
        id,
        block_type,
        content,
        reference,
        props,
        children,
    } = node;
    BlockNodeView {
        id,
        block_type,
        content,
        reference,
        props,
        children: children.into_iter().map(block_node_view).collect(),
    }
}

/// 打开或改完一篇文档的结果 → 线上的快照：树和版本号
pub(crate) fn document_snapshot_view(
    snapshot: wem_knowledge::workspace::DocumentSnapshot,
) -> DocumentSnapshot {
    let wem_knowledge::workspace::DocumentSnapshot { document, version } = snapshot;
    DocumentSnapshot {
        document: doc_tree_view(document),
        version,
    }
}

/// 索引里的一行 → 文档清单里的一篇。文件夹是路径去掉文件名那一段；条目哈希、时间、
/// 大小是索引自己记账用的，线上不带。
pub(crate) fn document_summary_view(doc: wem_knowledge::index::DocEntry) -> DocumentSummary {
    let wem_knowledge::index::DocEntry {
        doc_id,
        path,
        title,
        entry_hash: _,
        mtime_ms: _,
        size: _,
    } = doc;
    // 索引里记的就是包在工作空间里的相对路径：客户端不再需要自己还原文件名
    let folder = path.rsplit_once('/').map(|(folder, _)| folder);
    DocumentSummary {
        doc_id,
        title,
        folder: folder.unwrap_or_default().to_string(),
        path,
    }
}

/// 一条检索命中 → 线上的命中：三个字段一一对应
pub(crate) fn search_hit_view(hit: wem_knowledge::index::SearchHit) -> SearchHitView {
    let wem_knowledge::index::SearchHit {
        block_id,
        doc_id,
        body,
    } = hit;
    SearchHitView {
        block_id,
        doc_id,
        body,
    }
}

/// 取块的一项 → 线上的一项：找不到的块是 None，线上就是 null
pub(crate) fn block_lookup_view(entry: wem_knowledge::workspace::BlockLookup) -> BlockLookupView {
    let wem_knowledge::workspace::BlockLookup {
        block_id,
        doc_id,
        doc_title,
        block,
    } = entry;
    BlockLookupView {
        block_id,
        doc_id,
        doc_title,
        block: block.map(block_node_view),
    }
}

/// 放进资源的结果 → 线上的形状：这一版的快照和资源 ID
pub(crate) fn assets_put_result_view(
    put: wem_knowledge::workspace::AssetsPutResult,
) -> AssetsPutResult {
    let wem_knowledge::workspace::AssetsPutResult { snapshot, asset_id } = put;
    AssetsPutResult {
        snapshot: document_snapshot_view(snapshot),
        asset_id,
    }
}
