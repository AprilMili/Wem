//! 一次上下文预览的内核读模型：「下一步会发什么给模型」的只读视图。
//!
//! 报告是账对外的唯一读模型（占用、分段、压缩历史、警告）；出线的 ContextSnapshot
//! 由 daemon 投影。组合产物这一步还在：线上条目正文的来源是它，下一步 wire 按报告
//! 扩之后只剩报告。条目形状与登记口径都在这里定一次，界面看到的构成与本内核看到
//! 的是同一份。

use crate::agent::message::MessageKind;
use crate::agent::runtime::{ContextReport, ModelContext};

pub struct ContextView {
    /// 本次预览按哪个模型算的（预算与窗口都随它）
    pub model: String,
    /// 取预览时的上下文代数：随快照出线，客户端据此丢弃迟到的旧报告
    pub generation: u64,
    /// 下一步要发的组合产物（预览模式交回的那一份）
    pub context: ModelContext,
    pub stats: ContextStats,
    /// 占用与分段：预览按当前输入算出的那一份报告（账对外的唯一读模型）
    pub report: ContextReport,
}

pub struct ContextStats {
    pub environment_count: usize,
    pub message_count: usize,
    pub by_kind: Vec<(MessageKind, usize)>,
}
