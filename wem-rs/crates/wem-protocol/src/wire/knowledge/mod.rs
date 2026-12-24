//! 知识库的协议类型：块的类型、块树、改动的参数、接口上传的形状。
//!
//! 接口的形状按协议命名空间分文件：workspaces 工作空间，documents 文档清单与快照，
//! blocks 检索、取块与 Markdown 换算，assets 放资源；tree 是块树，change 与
//! document_change 是改动参数与变更通知，block_props 是块属性。
//!
//! 文件和接口用的是同一棵树，只有一处不同。文件里为了一条只写一个块，把属性平铺在
//! 块上；线上属性收在 props 里。收拢和摊开由读写文件的那一层负责。

mod assets;
mod block_props;
mod blocks;
mod change;
mod document_change;
mod documents;
mod tree;
mod workspaces;

pub use assets::{AssetsPutParams, AssetsPutResult};
pub use block_props::BlockProps;
pub use blocks::{
    BlockLookupView, BlockSearchView, BlocksFromMarkdownParams, BlocksFromMarkdownResult,
    BlocksLookupParams, BlocksLookupResult, BlocksToMarkdownParams, BlocksToMarkdownResult,
    SearchHitView,
};
pub use change::{BlockChange, Position};
pub use document_change::DocumentChangeNotification;
pub use documents::{
    DocumentList, DocumentSnapshot, DocumentSummary, DocumentsCollectParams,
    DocumentsOpenFileParams, DocumentsSaveFileParams, FolderSummary,
};
pub use tree::{BlockNodeView, DocTreeView};
pub use workspaces::{
    DiscoveredWorkspaceView, WorkspaceInfoView, WorkspacesDiscoverParams, WorkspacesDiscoverResult,
    WorkspacesInitParams, WorkspacesInitResult, WorkspacesListResult, WorkspacesOpenParams,
    WorkspacesOpenResult,
};
