//! 压缩策略：**要不要压、压哪一段**是可拔插的判据。
//!
//! 策略只表达偏好（`Keep` / 宁可机械折 `Mask` / 直接交摘要 `Summarize`）；
//! 「折完够不够小」「闸门开没开」「有没有 provider」这些是机制，留在 core。

use crate::agent::message::MessageKind;

use super::unit::{compact_line_tokens, hot_window_tokens, summary_target_tokens};

/// 一条消息给策略看的最小事实：不把 ContextEntry 整个掏出去
#[derive(Debug, Clone)]
pub struct CompactUnitFacts {
    pub kind: MessageKind,
    pub tokens: u32,
    /// 这一条已被折过（属于上一版摘要的一段）
    pub folded: bool,
    /// 这条里可丢的过程份额（ToolResult / Thinking 的 token）：策略据此判
    /// 「这段里有没有东西可折」
    pub maskable_tokens: u32,
}

/// 这一步的全部输入
#[derive(Debug, Clone)]
pub struct CompactionInput {
    pub used: u32,
    pub budget: u32,
    pub compact_threshold: f32,
    pub entries: Vec<CompactUnitFacts>,
    /// 本步已经机械折过一次（再折不划算）
    pub already_folded: bool,
}

/// 策略的回答。`Mask { upto }` 只是「宁可机械折 `[0..upto)`」，不承诺折完够小——
/// 够不够小由 core 拿 `masking::plan` 实测，不够就升级成摘要
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionDecision {
    Keep,
    Mask { upto: usize },
    Summarize { upto: usize },
}

pub trait CompactionStrategy: Send + Sync {
    fn decide(&self, input: &CompactionInput) -> CompactionDecision;
}

/// core 的默认策略：压缩线、热区、窗口一半（原 decide / unit 的那套判据）
#[derive(Debug, Default, Clone, Copy)]
pub struct ThresholdStrategy;

impl CompactionStrategy for ThresholdStrategy {
    fn decide(&self, input: &CompactionInput) -> CompactionDecision {
        let line = compact_line_tokens(input.budget, input.compact_threshold);
        let hot = hot_window_tokens(input.budget, input.compact_threshold);
        let target = summary_target_tokens(input.budget);
        // 收工：低于压缩线。刚折过一次还得看它压到哪（正文仍占大半个窗口就继续）
        if input.used <= line && !(input.already_folded && input.used > target) {
            return CompactionDecision::Keep;
        }
        let Some(upto) = hot_boundary_entries(&input.entries, hot) else {
            return CompactionDecision::Keep;
        };
        // 这段里有可丢的过程，且本步还没折过：宁可先折，够不够小交 core 实测
        if !input.already_folded
            && input.entries[..upto]
                .iter()
                .any(|e| !e.folded && e.maskable_tokens > 0)
        {
            return CompactionDecision::Mask { upto };
        }
        CompactionDecision::Summarize { upto }
    }
}

/// 与 `unit::hot_boundary` 同一算法（从尾部累加 token，越过热区的那条进范围），
/// 只是算在最小集上
fn hot_boundary_entries(entries: &[CompactUnitFacts], hot_tokens: u32) -> Option<usize> {
    let mut used = 0u32;
    let mut crossing = None;
    for index in (0..entries.len()).rev() {
        used += entries[index].tokens;
        if used > hot_tokens {
            crossing = Some(index);
            break;
        }
    }
    let mut cutoff = match crossing? {
        0 if entries.len() > 1 => 1,
        index => index,
    };
    while cutoff < entries.len() && entries[cutoff].kind == MessageKind::ToolResult {
        cutoff += 1;
    }
    (cutoff > 0 && cutoff < entries.len()).then_some(cutoff)
}
