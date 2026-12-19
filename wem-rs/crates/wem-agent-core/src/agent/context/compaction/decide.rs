//! 压缩决策 — 「这次要不要压、怎么压」的唯一判据
//!
//! 输入全是已经量好的量：占用只有一个出口（ContextUsage::used），视图只有
//! 一份（MessageView）。阈值（压缩线、热区、窗口一半）与全部判据都收在这里，
//! 组装管线只按返回值执行——判断散在管线里，同一段代码就会对同一个量给出
//! 两个答案（一边读估算、一边读校准后的占用），压完的结论也就各说各话。

use crate::agent::context::ContextPolicy;
use crate::agent::ledger::AgentMessage;

use super::masking::{self, FoldPlan};
use super::strategy::{CompactUnitFacts, CompactionDecision, CompactionInput, CompactionStrategy};
use super::unit::{self, compact_line_tokens, hot_window_tokens, summary_target_tokens};
use crate::agent::context::metering::usage::estimate_tokens;

#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Progress {
    /// 这一步已经机械折叠过一次。它同时是两件事的依据：再折一次只会把刚写好的
    /// 摘要又折一遍（终止保证），以及压完要看是否落到窗口一半以下（50% 判据）
    pub(crate) folded: bool,
    /// 上一圈的占用：同步摘要用，不降就停（再压一次只多付一次模型调用）
    pub(crate) previous_used: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SummaryGate {
    Allowed,
    Busy,
    Exhausted,
}

pub(crate) struct View<'a> {
    /// 本步占用：唯一出口（调用方先从 ContextUsage 读回，再交进来）
    pub(crate) used: u32,
    pub(crate) budget: u32,
    pub(crate) policy: &'a ContextPolicy,
    /// 内存视图：压缩范围与机械折叠的成品都从这里算
    pub(crate) messages: &'a [AgentMessage],
    pub(crate) progress: Progress,
    pub(crate) summary_gate: SummaryGate,
    /// 有没有模型接口：没有就只能挂后台，不能同步等
    pub(crate) has_api: bool,
    pub(crate) prompt: &'a dyn crate::agent::prompt_text::PromptText,
    /// 可拔插的压缩策略：要不要压、压哪一段由它说，机制（够不够小、闸门、provider）留在这里
    pub(crate) strategy: &'a dyn CompactionStrategy,
}

pub(crate) enum CompactStep {
    Stop(StopReason),
    /// 折这一份，落账后继续下一圈
    Mechanical(FoldPlan),
    /// 把同一段交给摘要
    Summary {
        keep_tail_messages: usize,
        mode: SummaryMode,
    },
}

/// 停手的原因。不压缩也留痕：上游只看得到「占用停在七成」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StopReason {
    BelowLine,
    Busy,
    Exhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SummaryMode {
    /// 装得下窗口：挂后台，本步照发，结果下一个 step 边界接上
    Background,
    /// 装不下窗口：本步同步等一次
    Blocking,
}

impl StopReason {
    pub(crate) fn trace(&self, used: u32, budget: u32) {
        match self {
            Self::BelowLine => {}
            Self::Busy => tracing::debug!(used, budget, "摘要任务在途或待应用，本次不再起"),
            Self::Exhausted => tracing::warn!(used, budget, "压不动已达上限，本次不压缩"),
        }
    }
}

/// 「要不要压」的唯一判据
pub(crate) fn decide(view: View<'_>) -> CompactStep {
    let line = compact_line_tokens(view.budget, view.policy.compact_threshold);
    let hot = hot_window_tokens(view.budget, view.policy.compact_threshold);
    // 占用 = 固定项（system + 工具声明 + 环境/runtime）+ 消息。固定项不在压缩范围
    // 里，是「压到窗口一半」的地板——先把三个分量记下来，别在没数据时加阈值
    let messages_tokens = estimate_tokens(view.messages);
    let fixed = view.used.saturating_sub(messages_tokens);
    let entries: Vec<CompactUnitFacts> = view
        .messages
        .iter()
        .map(|message| CompactUnitFacts {
            kind: message.kind().clone(),
            tokens: estimate_tokens(std::slice::from_ref(message)),
            folded: false,
            maskable_tokens: maskable_tokens(message),
        })
        .collect();
    let decision = view.strategy.decide(&CompactionInput {
        used: view.used,
        budget: view.budget,
        compact_threshold: view.policy.compact_threshold,
        entries,
        already_folded: view.progress.folded,
    });
    let cutoff = unit::hot_boundary(view.messages, hot);
    let tail_tokens = cutoff.map_or(messages_tokens, |cutoff| {
        estimate_tokens(&view.messages[cutoff..])
    });
    let head_tokens = messages_tokens.saturating_sub(tail_tokens);
    // 硬上限兜底：策略说 Keep，但窗口已经装不下——不能就这么停。
    // 这是机制不是策略：策略可以不知道怎么压，但装不下这件事必须有人管
    let decision = match decision {
        CompactionDecision::Keep if view.used > view.budget => match cutoff {
            Some(upto) => {
                tracing::warn!(
                    used = view.used,
                    budget = view.budget,
                    "策略说 Keep 但占用超过窗口：硬上限兜底改为压缩"
                );
                CompactionDecision::Summarize { upto }
            }
            None => CompactionDecision::Keep,
        },
        other => other,
    };
    if matches!(decision, CompactionDecision::Keep) {
        tracing::debug!(
            used = view.used,
            budget = view.budget,
            fixed,
            tail = tail_tokens,
            summary = head_tokens,
            "压缩收工：策略说 Keep（分量 fixed / tail / summary）"
        );
        return CompactStep::Stop(StopReason::BelowLine);
    }
    let target = summary_target_tokens(view.budget);
    let upto = match decision {
        CompactionDecision::Keep => unreachable!("Keep 已在上面的分支返回"),
        CompactionDecision::Mask { upto } => {
            // 策略说「宁可机械折」只是偏好：够不够小由 core 拿真实计划实测，
            // 折不动或折完仍在窗口一半以上就升级成摘要
            if let Some(plan) = masking::plan(view.messages, upto, view.prompt)
                && fixed + plan.after_tokens <= target
            {
                tracing::debug!(
                    used = view.used,
                    budget = view.budget,
                    fixed,
                    tail = tail_tokens,
                    summary = head_tokens,
                    after_fold = plan.after_tokens,
                    "机械折叠：折完能落到窗口一半以下"
                );
                return CompactStep::Mechanical(plan);
            }
            upto
        }
        CompactionDecision::Summarize { upto } => upto,
    };
    let _ = (line, cutoff);
    let keep_tail_messages = view.messages.len().saturating_sub(upto);
    match view.summary_gate {
        SummaryGate::Allowed => {}
        SummaryGate::Busy => return CompactStep::Stop(StopReason::Busy),
        SummaryGate::Exhausted => return CompactStep::Stop(StopReason::Exhausted),
    }
    let shrinks = view
        .progress
        .previous_used
        .is_none_or(|previous| view.used < previous);
    let mode = if view.used > view.budget && view.has_api && shrinks {
        SummaryMode::Blocking
    } else {
        SummaryMode::Background
    };
    CompactStep::Summary {
        keep_tail_messages,
        mode,
    }
}

/// 这条消息里可丢的过程份额（ToolResult 正文 / 推理草稿）：策略只拿它判
/// 「这段里有没有东西可折」，不用它是多少
fn maskable_tokens(message: &AgentMessage) -> u32 {
    use crate::model::vocabulary::ContentBlock;
    message
        .content()
        .iter()
        .map(|block| match block {
            ContentBlock::Thinking { text, .. } => {
                crate::agent::context::estimate_text_tokens(text)
            }
            ContentBlock::ToolResult { content, .. } => content
                .iter()
                .map(|sub| match sub {
                    ContentBlock::Text { text } => {
                        crate::agent::context::estimate_text_tokens(text)
                    }
                    _ => 0,
                })
                .sum::<u32>()
                .saturating_add(1),
            _ => 0,
        })
        .sum()
}

/// 压完之后是否仍贴着压缩线（压不动的判据，与 decide 的收工判据同源）
pub(crate) fn over_line(used: u32, budget: u32, policy: &ContextPolicy) -> bool {
    used >= compact_line_tokens(budget, policy.compact_threshold)
}
