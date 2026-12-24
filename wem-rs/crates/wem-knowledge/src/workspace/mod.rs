//! 工作空间：一个文件夹，加上放在它里面的 .wem 目录。形状和 git 仓库一样。
//!
//! 文件夹里是事实：文档包一篇一个文件，别的文件随用户放。.wem 里是从这些文件算出来的
//! 东西，现在只有索引库。删掉 .wem，文件夹就不再是工作空间，文档一个不少。
//!
//! 它是文档唯一的写入口。改一篇文档只有一条路：打开包、在树上改、存盘、重建这一篇的索引。
//! 这几步拆到别处就保证不了一起成功，所以都收在这里。
//!
//! 路径按工作空间根的相对路径记，索引跟着文件夹走，整个工作空间搬走也不会断。
//! 只读索引的事不在这里，列文档、搜正文、查反链直接问索引。

mod discover;
mod documents;
mod folders;
mod naming;
mod scan;
mod types;
mod workspace;

pub use discover::{DiscoveredWorkspace, discover};
pub use scan::{BrokenPackage, Scan};
pub use types::{AssetsPutResult, BlockLookup, DocumentSnapshot, MissingDocument, WorkspaceError};
pub use workspace::Workspace;
