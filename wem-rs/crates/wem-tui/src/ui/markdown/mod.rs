//! Markdown 渲染：Parse/Render 分离 + 缓存。
//!
//! parse(text) → ParsedMarkdown（宽度无关，含 syntect 高亮），缓存到 ChatEntry。
//! render_parsed(parsed, width) → Vec<Line>（宽度感知 word-wrap + 边框）。
//! resize 时只重走 render，零解析开销。

mod code;
mod parse;
mod render;
mod table;

pub use code::code_body_lines;
pub use parse::{IncrementalHighlighter, MdBlock, ParsedMarkdown, parse, stable_prefix_len};
pub use render::{render_parsed, render_parsed_trim};
