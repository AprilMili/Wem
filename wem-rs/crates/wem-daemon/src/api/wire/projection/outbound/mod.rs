//! 出线投影：内核对象 → 线上对象。两边定义的分工见 mod.rs。
//!
//! 按线上的东西分文件，找某个响应的投影就按名字进：
//! message 消息与内容块、run 排队输入与一轮的收尾、session 会话/名册/回退点/任务输出、
//! snapshot 成员快照与历史、config 模型与思考档位、context 上下文快照、stats 统计、
//! permission 权限、pending 挂起审批与提问、audio 语音后端、files 目录与文件、
//! knowledge 文档、块树与资源。
//!
//! 入线方向在 inbound/，事件方向在 events.rs。
//!
//! 只有别处用到的投影在这里转出；同一个文件里互相用的走子模块路径。

mod audio;
mod config;
mod context;
mod files;
mod knowledge;
mod message;
mod pending;
mod permission;
mod run;
mod session;
mod snapshot;
mod stats;

pub(crate) use audio::audio_status_view;
pub(crate) use config::thinking_level_config;
pub(crate) use context::{compact_view, context_view};
pub(crate) use files::{directory_listing_view, file_content_view, file_write_outcome_view};
pub(crate) use knowledge::{
    assets_put_result_view, block_lookup_view, block_node_view, document_snapshot_view,
    document_summary_view, search_hit_view,
};
pub(crate) use message::kind_view;
pub(crate) use pending::user_question_view;
pub(crate) use permission::{decision_reason_view, permission_snapshot_view, rule_update_view};
pub(crate) use run::{delivery_mode_view, inbound_source_view, run_outcome_view};
pub(crate) use session::{
    rewind_point_view, session_metadata_view, session_summary_view, session_view, task_output_view,
};
pub(crate) use snapshot::{agent_view, history_page_view};
pub(crate) use stats::stats_view;
