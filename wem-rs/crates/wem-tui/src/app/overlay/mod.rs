//! 浮层与整块浮起页面的状态机：居中浮层与列表导航（state）、/config 表单
//!（四层：列表 → 编辑 / 模型选择）、下一次 Step 上下文的只读快照页。

pub mod config_form;
mod context_view;
mod state;

pub use context_view::{ContextSection, ContextViewState};
pub use state::{OverlayKind, OverlayState};
pub(crate) use state::{fuzzy_contains, list_nav_key};
