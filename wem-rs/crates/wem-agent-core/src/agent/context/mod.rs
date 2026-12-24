//! 上下文的规则：账 → 有效消息与折叠、重复结果折叠、纯组装、压缩的边界与阈值、计量。
//!
//! 这里只有不认产品、不持每 agent 状态的那部分规则。有状态的编排（装配管线、
//! 调模型的摘要、后台任务、管理器）、文案与本机探针的实现在 wem-agent 的
//! agent::context；请求、产物与报告的形状（ModelContext、ContextEntry、UsageSamples、
//! ContextReport、ContextManagerConfig）在 agent::runtime。

mod compaction_unit;
mod image_budget;
mod message_view;
mod repeat_results;
mod request_composer;
mod usage_metering;

pub use compaction_unit::{
    compact_line_tokens, hot_boundary, hot_window_tokens, select_compact_split,
    summary_target_tokens,
};
pub use image_budget::limit_request_images;
pub use message_view::{MessageFold, MessageView};
pub use request_composer::{CompositionInput, compose};
pub use usage_metering::{ContextUsage, estimate_tokens};
