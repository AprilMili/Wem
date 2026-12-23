//! 压缩决策 — 「这次要不要压、怎么压」的唯一判据
//!
//! 输入全是已经量好的量：占用只有一个出口（ContextUsage::used），视图只有
//! 一份（MessageView）。阈值（压缩线、热区、窗口一半）与全部判据都收在这里，
//! 组装管线只按返回值执行——判断散在管线里，同一段代码就会对同一个量给出
//! 两个答案（一边读估算、一边读校准后的占用），压完的结论也就各说各话。
//!
//! 两条线分清楚：压缩线（预算 × 阈值）只是「该压了」的触发信号，预算本身是
//! 硬上限。装得下（used ≤ 预算）时压不动就收工，管线照发；装不下时压不成就是
//! Unfit，管线本步不发送。所以同一个「压不下去」在这里有两个出口，分界只有
//! 占用越过预算没有。
//!
//! 判据只有这一套：过线才压；压的范围是热区之外的那段；这段里还有可丢的
//! 过程份额（工具结果正文、推理草稿）就先机械折，折不到窗口一半以下再交摘要。

use crate::agent::message::AgentMessage;
use crate::agent::runtime::{ContextManagerConfig, OverflowCause, Prompt};

use super::masking::{self, FoldPlan};
use wem_agent_core::agent::context::{
    compact_line_tokens, estimate_tokens, hot_boundary, hot_window_tokens, summary_target_tokens,
};

/// 这一步已经用掉的压缩手段：同一手段再试一次没有收益，只多花一次模型调用
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct Attempted {
    /// 机械折叠用过一次。再折只会把刚写好的摘要又折一遍；它同时是「折完要不要
    /// 看是否落到窗口一半以下」的依据（50% 判据只对刚折过的那一圈成立）
    pub(crate) folded: bool,
    /// 同步摘要用过一次。摘要成功而占用仍在硬限之上时不再压第二次：那时范围里
    /// 只剩上一版摘要，再问一次模型只是「摘要压摘要」
    pub(crate) summarized: bool,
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
    /// 上下文管理器的配置：压缩线从它读
    pub(crate) config: &'a ContextManagerConfig,
    /// 内存视图：压缩范围与机械折叠的成品都从这里算
    pub(crate) messages: &'a [AgentMessage],
    pub(crate) attempted: Attempted,
    pub(crate) summary_gate: SummaryGate,
    pub(crate) prompt: &'a dyn Prompt,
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
    /// 装不下预算、这一步又压不成：不许发送，按这条原因失败
    Unfit(OverflowCause),
}

/// 停手的原因。不压缩也留痕：上游只看得到「占用停在七成」。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StopReason {
    BelowLine,
    /// 越过压缩线，但没有可压的范围（整段历史都在热区里，或只剩一条可压）
    NothingToCompact,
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
            Self::NothingToCompact => tracing::debug!(
                used,
                budget,
                "越过压缩线但没有可压的范围（装得下，照发）：整段历史都在热区里"
            ),
            Self::Busy => tracing::debug!(used, budget, "摘要任务在途或待应用，本次不再起"),
            Self::Exhausted => {
                tracing::warn!(used, budget, "压不动已达上限（装得下，照发），不再自动摘要")
            }
        }
    }
}

/// 「要不要压」的唯一判据
pub(crate) fn decide(view: View<'_>) -> CompactStep {
    let over_cap = view.used > view.budget;
    let hot = hot_window_tokens(view.budget, view.config.compact_threshold);
    let target = summary_target_tokens(view.budget);
    // 占用 = 固定项（system + 工具声明 + 环境/runtime）+ 消息。固定项不在压缩范围
    // 里，是「压到窗口一半」的地板——先把三个分量记下来，别在没数据时加阈值
    let messages_tokens = estimate_tokens(view.messages);
    let fixed = view.used.saturating_sub(messages_tokens);
    // 压缩范围只有一处定义（内核 agent::context 的 hot_boundary）：机械折叠与摘要压的是同一段
    let cutoff = hot_boundary(view.messages, hot);
    let tail_tokens = cutoff.map_or(messages_tokens, |cutoff| {
        estimate_tokens(&view.messages[cutoff..])
    });
    let head_tokens = messages_tokens.saturating_sub(tail_tokens);

    // 收工：低于压缩线。刚折过一次还要看是否落到窗口一半以下——折完仍占
    // 大半个窗口就继续压（正文占大头，机械折叠帮不上）
    if !over_line(view.used, view.budget, view.config)
        && !(view.attempted.folded && view.used > target)
    {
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
        return halt(
            over_cap,
            StopReason::NothingToCompact,
            OverflowCause::NothingToCompress,
        );
    };
    // 这段里还有可丢的过程份额、且本步还没折过：先机械折（瞬时、不花模型）。
    // 偏好不等于够小：折完能落到窗口一半以下才收工，否则同一段交摘要
    if !view.attempted.folded && view.messages[..upto].iter().any(|m| maskable_tokens(m) > 0) {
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
        // 装得下：等后台那一份（下一个 step 边界落地），本步照发
        SummaryGate::Busy if !over_cap => return CompactStep::Stop(StopReason::Busy),
        // 装不下：不等——在途那份落地时代际已推进，会被丢弃；这一步必须压出来
        SummaryGate::Busy => {}
        SummaryGate::Exhausted => {
            return halt(
                over_cap,
                StopReason::Exhausted,
                OverflowCause::AutoCompactionStalled,
            );
        }
    }
    if !over_cap {
        return CompactStep::Summary {
            keep_tail_messages,
            mode: SummaryMode::Background,
        };
    }
    if view.attempted.summarized {
        return CompactStep::Unfit(OverflowCause::StillOverBudget);
    }
    CompactStep::Summary {
        keep_tail_messages,
        mode: SummaryMode::Blocking,
    }
}

/// 同一条「压不下去」的两个出口：装得下就收工照发，装不下就不许发送
fn halt(over_cap: bool, stop: StopReason, unfit: OverflowCause) -> CompactStep {
    if over_cap {
        CompactStep::Unfit(unfit)
    } else {
        CompactStep::Stop(stop)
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

/// 用量越过了压缩线吗。压缩的触发判据（decide 的收工判据）与压不动的记账判据
/// 共用这一个式子：两处各写一遍，一格之差就会一边收工一边记「压完仍超线」，
/// 压不动计数被推到上限，自动压缩从此停掉
pub(crate) fn over_line(used: u32, budget: u32, config: &ContextManagerConfig) -> bool {
    used > compact_line_tokens(budget, config.compact_threshold)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 压缩线是「严格越过」：刚好落在线上的用量不触发压缩，也不许被记成
    /// 「压完仍超线」——否则压不动计数会把自动压缩停在一个本来已经够小的历史上
    #[test]
    fn the_over_line_predicate_is_strictly_above_the_compact_line() {
        let config = ContextManagerConfig::default();
        let budget = 200_000;
        let line = compact_line_tokens(budget, config.compact_threshold);

        assert!(!over_line(line, budget, &config), "刚好落在线上的不算越过");
        assert!(
            over_line(line + 1, budget, &config),
            "多一个 token 才算越过"
        );
    }

    /// 判据的契约，也是管线敢「只按返回值执行、不再判一遍」的依据：越过预算这条
    /// 线只有 decide 一处画。装得下时绝不出现「同步压」或「压不进」（压不动就
    /// 收工照发）；装不下时只有这两条路——当场同步压，或者判压不进
    #[test]
    fn over_the_budget_only_ever_compacts_blocking_or_refuses() {
        let prompt = crate::agent::prompt::DefaultPrompt;
        let config = ContextManagerConfig::default();
        // 全是正文：机械折叠无从下手，这一格只考摘要与两个出口
        let messages = vec![
            AgentMessage::user("字".repeat(60_000)),
            AgentMessage::user("字".repeat(30_000)),
        ];
        let gates = [
            SummaryGate::Allowed,
            SummaryGate::Busy,
            SummaryGate::Exhausted,
        ];
        let attempts = [
            Attempted::default(),
            Attempted {
                folded: true,
                summarized: false,
            },
            Attempted {
                folded: false,
                summarized: true,
            },
        ];
        for gate in gates {
            for attempted in attempts {
                for used in [10_000u32, 85_000, 100_000, 100_001, 130_000] {
                    let step = decide(View {
                        used,
                        budget: 100_000,
                        config: &config,
                        messages: &messages,
                        attempted,
                        summary_gate: gate,
                        prompt: &prompt,
                    });
                    let refuses = matches!(
                        step,
                        CompactStep::Unfit(_)
                            | CompactStep::Summary {
                                mode: SummaryMode::Blocking,
                                ..
                            }
                    );
                    assert_eq!(
                        refuses,
                        used > 100_000,
                        "used={used} gate={gate:?} attempted={attempted:?}：\
                         装得下时不许出现同步压或压不进，装不下时只许这两条路"
                    );
                }
            }
        }
    }

    /// 判据自己下的三种「压不成」各归各的原因：文案按原因说为什么，归错用户就按错的方向去修
    #[test]
    fn unfit_reports_the_cause_that_actually_stopped_it() {
        let prompt = crate::agent::prompt::DefaultPrompt;
        let config = ContextManagerConfig::default();
        let prose = vec![
            AgentMessage::user("字".repeat(60_000)),
            AgentMessage::user("字".repeat(30_000)),
        ];
        // 一条 130k 的消息：热区之外没有可压的范围
        let single = vec![AgentMessage::user("字".repeat(130_000))];
        let cause = |messages: &[AgentMessage], gate: SummaryGate, attempted: Attempted| {
            let step = decide(View {
                used: 130_000,
                budget: 100_000,
                config: &config,
                messages,
                attempted,
                summary_gate: gate,
                prompt: &prompt,
            });
            match step {
                CompactStep::Unfit(cause) => cause,
                CompactStep::Summary {
                    mode: SummaryMode::Blocking,
                    ..
                } => panic!("这一格该直接判压不进"),
                CompactStep::Summary { mode, .. } => panic!("装不下不该挂后台摘要: {mode:?}"),
                CompactStep::Stop(reason) => panic!("装不下不该收工: {reason:?}"),
                CompactStep::Mechanical(_) => panic!("全是正文，没有可折的过程"),
            }
        };

        assert_eq!(
            cause(&single, SummaryGate::Allowed, Attempted::default()),
            OverflowCause::NothingToCompress
        );
        assert_eq!(
            cause(&prose, SummaryGate::Exhausted, Attempted::default()),
            OverflowCause::AutoCompactionStalled
        );
        assert_eq!(
            cause(
                &prose,
                SummaryGate::Allowed,
                Attempted {
                    folded: false,
                    summarized: true,
                }
            ),
            OverflowCause::StillOverBudget
        );
    }
}
