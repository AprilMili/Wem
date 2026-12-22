//! TUI 应用状态机（模块入口）。
//!
//! 一个 App 由几个状态机组合而成，一个状态机一个目录：
//! root（App 根状态）、chat（对话）、units（执行单元与观察视图）、
//! render_cache（渲染缓存的键与失效）、session（会话操作、恢复重建与本地记忆）、
//! overlay（浮层）、
//! input（输入编辑）、key_handling（键盘语义）、agent_events（事件落回状态）、
//! async_ops（用户动作变成后台命令）。
//!
//! 顶层另有 tool_display.rs：工具展示语义表（ui 也从这里取，方向单一）。
//! thinking.rs 是思考档位的词表、/status 行与 /model 浮层的预览。
//! 斜杠命令在 tui 根 commands.rs（内置表与分派）与 custom_command.rs（.wem/commands
//! 文件）。
//!
//! 引用一律走真路径（crate::app::root::env 这种），不另立搬家前的别名。

pub mod agent_events;
pub mod async_ops;
pub mod chat;
pub mod input;
pub mod key_handling;
pub mod mouse_ops;
pub mod overlay;
pub mod render_cache;
pub mod root;
pub mod session;
pub mod thinking;
pub mod tool_display;
pub mod units;

// ─── 名字转出 ───────────────────────────────────────────────

pub use chat::{
    ChatEntry, ChatState, ChatView, ScrollState, ThinkingKey, ToolCallStatus, args_description,
    project_message, summarize_args,
};
pub use input::{InputState, split_image_refs};
pub use overlay::{ContextSection, ContextViewState, OverlayKind, OverlayState};
pub use root::{AgentComm, App, AppPhase, EnvInfo, Modal, PendingPermission, RetryWait};
pub use session::{LandingScope, LandingState};
pub use units::{ObserveTarget, UnitsState};
