//! 块树：一篇文档的正文——文档、块、块的属性、块的类型、正文里的 wem 地址，和块按类型
//! 升级的迁移。
//!
//! 知识库自己的领域模型，管语义：类型属于哪一族、能装什么子块、现在是第几版、老版本
//! 怎么升、改完合不合规矩、怎么进索引。
//! 文件里的那份同形结构在 wem-doc（Document、Block），只管原样存取——认不出的类型和字段
//! 一律留着，不判断含义。两份的换算在 crate::wemd。
//!
//! 线上的同形类型在 wem-protocol，两份各自独立，换算只在 daemon 的接口层。

mod block_node;
mod block_props;
mod block_type;
mod doc_tree;
mod link;
mod migration;

pub use block_node::BlockNode;
pub use block_props::BlockProps;
pub use block_type::{BlockSpec, BlockType, ChildRule, Family};
pub use doc_tree::DocTree;
pub use link::LinkKind;
pub use migration::upgrade;
