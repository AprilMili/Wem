//! 块 ↔ 文字：给 AI 的纯文本、Markdown 的导入导出。
//!
//! 三个调用方（界面的复制粘贴、AI 读文档、导入导出文件）都从这里走，不各写一份。
//! 纯文本和 Markdown 导出是同一个遍历的两种形式（text），导入是它的一份解析器（markdown）。
//! 两种形式只有下面这几个入口；text 里的 TextForm 和遍历是它们共用的实现。

mod markdown;
mod plain_text;
mod text;

pub use markdown::{block_to_markdown, from_markdown, to_markdown};
pub(crate) use markdown::{inline_markdown_options, markdown_options};
pub use plain_text::{block_plain_text, plain_text};
