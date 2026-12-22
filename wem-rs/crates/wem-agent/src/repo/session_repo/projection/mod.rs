//! 读投影不变量
//!
//! 磁盘上的消息日志与历史操作只追加不改写；当前有效的对话、界面历史、回退点、
//! 会话列表都是从这里现算出来的投影。投影一行都不写；读失败交回调用方，不
//! 拿空视图顶替——「读不出来」和「本来就没有历史」是两件事，界面按前者报错、
//! 按后者显示空会话。
//!
//! 各视图共用同一条重放规则：消息按 seq 升序，操作在自己的 at_seq 处生效。
//! 压缩让旧摘要消隐、清空清掉全部、回退把视图截到目标处，但磁盘行一条都不删
//! ——回退之后还要能往回看。
//!
//! 行从 wem-db 来，正文是 JSON：坏行的告警与到领域对象的折叠都在这里，
//! 存储层不知道 AgentMessage、HistoryAction 是什么。

mod effective_view;
mod history_page;
mod log;
mod rewind_points;
mod session_list;
mod timeline_view;

pub(crate) use effective_view::fold_entries;
pub use effective_view::{effective_messages, effective_messages_up_to};
pub use history_page::{HistoryEntry, HistoryPage, history_page};
pub use log::{
    LoadedMessage, has_messages, load_actions, load_messages, load_messages_after,
    load_recent_tool_calls, max_seq,
};
pub(crate) use rewind_points::tool_pairs_complete;
pub use rewind_points::{
    RewindCandidate, RewindPoint, RewindPointKind, rewind_candidates, rewind_committed_after,
    rewind_target_visible,
};
pub use session_list::{SessionSummary, exists, list_session_summaries, session_folder};
pub use timeline_view::timeline_rows;
