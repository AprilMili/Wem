//! 浮层与整块浮起页面的状态机：居中浮层与列表导航（overlay_state）、/config 表单
//!（四层：列表 → 编辑 / 模型选择）、下一次 Step 上下文的只读快照页。

pub mod config_form;
mod context_view;
mod overlay_state;

pub use context_view::{ContextSection, ContextViewState};
pub use overlay_state::{OverlayKind, OverlayState};
pub(crate) use overlay_state::{fuzzy_contains, list_nav_key};
