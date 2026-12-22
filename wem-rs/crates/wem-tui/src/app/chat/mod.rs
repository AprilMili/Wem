//! 对话状态机（模块入口）。
//!
//! 纯对话显示逻辑，不依赖 input/agent。一个对话视图 = 条目状态 + 滚动状态：
//! 条目与工具卡分组在 entry，逐块渲染缓存在 blocks，AgentMessage 到 ChatEntry 的唯一
//! 投影在 projection（实时与重建两条路径共用），流式正文的匀速显形泵在
//! stream_pacer、输出速率估计在 stream_rate，滚动与选区在 scroll。

mod blocks;
mod chat_state;
mod entry;
mod projection;
mod scroll;
pub mod stream_pacer;
mod stream_rate;

pub use blocks::{ChatRender, FenceRender, StreamingRender, VisualBlock};
pub(crate) use blocks::{Region, block_of, fill_key, fill_regions, region_animating};
pub use chat_state::{ChatState, ChatView};
pub(crate) use entry::settle_stuck_entries;
pub use entry::{
    ChatEntry, ThinkingKey, ToolCallStatus, args_description, group_is_edit, summarize_args,
    tool_groups,
};
pub use projection::project_message;
pub use scroll::ScrollState;
