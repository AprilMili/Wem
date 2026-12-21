//! 压缩决策 — 「这次要不要压、怎么压」的唯一判据
//!
//! 输入全是已经量好的量：占用只有一个出口（ContextUsage::used），视图只有
//! 一份（MessageView）。阈值（压缩线、热区、窗口一半）与全部判据都收在这里，
//! 组装管线只按返回值执行——判断散在管线里，同一段代码就会对同一个量给出
//! 两个答案（一边读估算、一边读校准后的占用），压完的结论也就各说各话。
//!
//! 判据只有这一套：过线才压；压的范围是热区之外的那段；这段里还有可丢的
//! 过程份额（工具结果正文、推理草稿）就先机械折，折不到窗口一半以下再交摘要。

use crate::agent::message::AgentMessage;
use crate::agent::runtime::ContextPolicy;

use super::masking::{self, FoldPlan};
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
    pub(crate) prompt: &'a dyn crate::agent::prompt::AssemblyPrompt,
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
    let target = summary_target_tokens(view.budget);
    // 占用 = 固定项（system + 工具声明 + 环境/runtime）+ 消息。固定项不在压缩范围
    // 里，是「压到窗口一半」的地板——先把三个分量记下来，别在没数据时加阈值
    let messages_tokens = estimate_tokens(view.messages);
    let fixed = view.used.saturating_sub(messages_tokens);
    // 压缩范围只有一处定义（unit::hot_boundary）：机械折叠与摘要压的是同一段
    let cutoff = unit::hot_boundary(view.messages, hot);
    let tail_tokens = cutoff.map_or(messages_tokens, |cutoff| {
        estimate_tokens(&view.messages[cutoff..])
    });
    let head_tokens = messages_tokens.saturating_sub(tail_tokens);

    // 收工：低于压缩线。刚折过一次还要看是否落到窗口一半以下——折完仍占
    // 大半个窗口就继续压（正文占大头，机械折叠帮不上）
    if view.used <= line && !(view.progress.folded && view.used > target) {
        tracing::debug!(
            used = view.used,
            budget = view.budget,
            fixed,
            tail = tail_tokens,
            summary = head_tokens,
            "压缩收工：低于压缩线（分量 fixed / tail / summary）"
        );
        return CompactStep::Stop(StopReason::BelowLine);
    }
    // 整段历史都在热区里，或只剩一条可压：没有可压的范围
    let Some(upto) = cutoff else {
        tracing::debug!(
            used = view.used,
            budget = view.budget,
            "越过压缩线但没有可压的范围：整段历史都在热区里"
        );
        return CompactStep::Stop(StopReason::BelowLine);
    };
    // 这段里还有可丢的过程份额、且本步还没折过：先机械折（瞬时、不花模型）。
    // 偏好不等于够小：折完能落到窗口一半以下才收工，否则同一段交摘要
    if !view.progress.folded && view.messages[..upto].iter().any(|m| maskable_tokens(m) > 0) {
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
    }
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

/// 这条消息里可丢的过程份额（ToolResult 正文 / 推理草稿）：判据只拿它判
/// 「这段里有没有东西可折」，不用它是多少
fn maskable_tokens(message: &AgentMessage) -> u32 {
    use wem_agent_core::agent::estimate::estimate_text_tokens;
    use wem_agent_core::model::vocabulary::ContentBlock;
    message
        .content()
        .iter()
        .map(|block| match block {
            ContentBlock::Thinking { text, .. } => estimate_text_tokens(text),
            ContentBlock::ToolResult { content, .. } => content
                .iter()
                .map(|sub| match sub {
                    ContentBlock::Text { text } => estimate_text_tokens(text),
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
