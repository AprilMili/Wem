//! 执行单元与观察视图状态机：会话名下的执行单元（主 agent / 子 agent / 后台任务）
//! 由 roster 推送维护，观察目标决定主区画谁，当前视图的分派在 active_view。

mod active_view;
mod state;

pub(crate) use state::unit_shown;
pub use state::{EntityStatus, ObserveTarget, SubUsage, UnitsState};
