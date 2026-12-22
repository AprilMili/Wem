//! 文档内核：一篇 wemd 文档的对象模型、读写与查询。
//!
//! 文件里的形状由这里定（块树、属性、认不出的类型与字段一律留着）；语义判断在
//! wem-knowledge 的 tree，它拿这份结构换成自己的领域模型。改树也在那边
//!（wem-knowledge 的 editing）：这里只负责原样存取，不带第二套编辑语义

#![warn(unreachable_pub)]

mod archive;
mod asset;
mod block;
mod body;
mod document;
mod manifest;
mod parse;
mod write;

#[cfg(test)]
mod tests;

pub use archive::{ArchiveEntry, ArchiveError};
pub use asset::{Asset, AssetId};
pub use block::{Block, Blocks};
pub use body::BodyError;
pub use document::{Document, Unrecognized};
pub use parse::ParseError;
pub use write::WriteError;
