//! 知识库的入线投影：线上传进来的块、位置与改动 → 知识库的写法。

use wem_protocol::wire::knowledge::{BlockChange, BlockNodeView, Position};

/// 线上传进来的一个块 → 知识库的块：六个字段一一对应，子块跟着翻
pub(crate) fn block_node(block: BlockNodeView) -> wem_knowledge::tree::BlockNode {
    let BlockNodeView {
        id,
        block_type,
        content,
        reference,
        props,
        children,
    } = block;
    wem_knowledge::tree::BlockNode {
        id,
        block_type,
        content,
        reference,
        props,
        children: children.into_iter().map(block_node).collect(),
    }
}

/// 放到哪里 → 知识库的位置：三个字段一一对应
pub(crate) fn position(at: Position) -> wem_knowledge::editing::Position {
    let Position {
        parent,
        after,
        before,
    } = at;
    wem_knowledge::editing::Position {
        parent,
        after,
        before,
    }
}

/// 要改哪些地方 → 知识库的改动：五个字段一一对应。「键不出现就是不动」在解参数时
/// 已经分过，这里只搬。
pub(crate) fn block_change(change: BlockChange) -> wem_knowledge::editing::BlockChange {
    let BlockChange {
        block_type,
        content,
        reference,
        set_props,
        remove_props,
    } = change;
    wem_knowledge::editing::BlockChange {
        block_type,
        content,
        reference,
        set_props,
        remove_props,
    }
}
