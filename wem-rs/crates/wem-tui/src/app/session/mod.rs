//! 会话状态机：列表加载、恢复 / 创建、统计与本地状态（tui-state.json）读写（ops），
//! 启动页（landing）。

mod landing;
pub mod ops;

pub use landing::{LandingScope, LandingState};
