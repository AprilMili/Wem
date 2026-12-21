//! 压缩：超线之后怎么缩。
//!
//! 阈值只在 decide 里用；transform 是循环面前的唯一出口（触发、压不动通知、
//! 超窗恢复都经它）。background 把摘要挪到执行之外跑，等 Step 边界应用。
//! 判据只有一套，写在 decide 里：不按名注册、不在配置里选。

pub(crate) mod background;
pub(super) mod compact;
pub(super) mod decide;
pub(super) mod masking;
pub(super) mod unit;

pub use compact::SummaryRequest;
