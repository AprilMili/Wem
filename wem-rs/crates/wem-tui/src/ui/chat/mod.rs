//! 对话区渲染：条目、流式文本、工具卡片、观察视图。
//!
//! 逐块增量：按块（单个条目 / 一个同类工具组）缓存渲染结果，只有内容版本或展开态
//! 变了的块重建，其余整体复用——长对话因此不必每帧全量重建。虚拟窗口只画可见行，
//! 配色统一走 theme。

mod entries;
pub mod observe;
pub mod streaming;
mod tool_cards;
mod view;

pub use view::{full_visual_of, render_in_area, render_view};
