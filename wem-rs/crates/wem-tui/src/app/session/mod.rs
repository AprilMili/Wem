//! 会话状态机：App 的会话操作（ops：列表加载、恢复 / 创建、模型选择、统计与
//! 上下文请求），恢复会话的历史窗口与重建（history_window），本地状态文件
//! tui-state.json 的读写（tui_state），启动页（landing）。

mod history_window;
mod landing;
pub mod ops;
mod tui_state;

pub(crate) use history_window::{HistoryWindow, rebuild_entries, snapshot_history};
pub use landing::{LandingScope, LandingState};
pub(crate) use tui_state::{load_tui_state, save_tui_state};
