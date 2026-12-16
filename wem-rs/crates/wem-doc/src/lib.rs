//! 文档内核：一篇 wemd 文档的对象模型、读写与查询。
//!
//! 文件里的形状由这里定（块树、属性、认不出的类型与字段一律留着）；语义判断在
//! wem-knowledge 的 tree，它拿这份结构换成自己的领域模型。

#![warn(unreachable_pub)]

mod archive;
mod block;
mod body;
mod document;
mod edit;
mod manifest;
mod parse;
mod reserve;
mod write;

#[cfg(test)]
mod tests;

pub use archive::{ArchiveEntry, ArchiveError};
pub use block::{Block, BlockType, Blocks};
pub use body::BodyError;
pub use document::{Asset, AssetId, Document, Unrecognized};
pub use edit::{Applied, ApplyError, BlockVersion, InsertAt, Op, Stale};
pub use parse::ParseError;
pub use reserve::{Reservation, ReserveError};
pub use write::WriteError;
