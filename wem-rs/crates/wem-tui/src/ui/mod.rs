//! UI 渲染层：状态 → Buffer，纯函数，不持可变状态、不做 async。
//!
//! 按画面面分目录，一个目录一个面：base（基础原语）、chat（对话区）、markdown、
//! overlay（整块浮起的面）、shell（外壳与固定控件，ui::render 是唯一入口）。
//!
//! 引用一律走真路径（crate::ui::base::text 这种），不另立搬家前的别名。

pub mod base;
pub mod chat;
pub mod markdown;
pub mod overlay;
pub mod shell;

pub use shell::screen::render;
