//! 一次运行的投影：排队输入、投递档位、入站来源，以及一轮怎么收尾。
//!
//! 入站来源的内核那一侧只有种类名（业务词汇）与搬过来的身份，这里按种类名查表出线。

use wem_protocol::wire::agent::run::{
    DeliveryMode, InboundSourceView, QueuedInputView, RunEnded, RunOutcome,
};

// ─── 排队输入与投递档位 ─────────────────────────────────────────

/// 排队输入 → 线上条目：档位在线上是那两个字符串（接口形状的约定），内核用枚举
pub(crate) fn queued_input_view(
    input: &wem_agent_core::agent::inbox::PendingMessage,
) -> QueuedInputView {
    QueuedInputView {
        id: input.id.clone(),
        text: input
            .input
            .message
            .text_content()
            .unwrap_or_default()
            .to_string(),
        timing: match input.input.timing {
            wem_agent::agent::inbox::DeliveryTiming::NextStep => "next_step",
            wem_agent::agent::inbox::DeliveryTiming::NextTurn => "next_turn",
        }
        .to_string(),
    }
}

/// 投递档位两档一一对应
pub(crate) fn delivery_mode_view(timing: wem_agent::agent::inbox::DeliveryTiming) -> DeliveryMode {
    match timing {
        wem_agent::agent::inbox::DeliveryTiming::NextStep => DeliveryMode::Steer,
        wem_agent::agent::inbox::DeliveryTiming::NextTurn => DeliveryMode::FollowUp,
    }
}

/// 入站来源六档一一对应：内核只给种类名（业务词汇）与搬过来的身份，按种类名
/// 查表出线。不认识的、或缺身份的，落 system 并留一条 warn
pub(crate) fn inbound_source_view(
    origin: &wem_agent::agent::inbox::InputOrigin,
) -> InboundSourceView {
    match origin.kind.as_str() {
        "user" => InboundSourceView::User,
        "task" => match origin.id.as_deref() {
            Some(id) => InboundSourceView::Task { id: id.to_string() },
            None => missing_identity("task"),
        },
        "task_progress" => match origin.id.as_deref() {
            Some(id) => InboundSourceView::TaskProgress { id: id.to_string() },
            None => missing_identity("task_progress"),
        },
        "sub_agent" => match origin.id.as_deref() {
            Some(id) => InboundSourceView::SubAgent {
                id: id.to_string(),
                name: origin
                    .display_name
                    .as_deref()
                    .unwrap_or_default()
                    .to_string(),
            },
            None => missing_identity("sub_agent"),
        },
        "timer" => InboundSourceView::Timer,
        "system" => InboundSourceView::System,
        other => {
            tracing::warn!(kind = other, "未知的入站来源种类，出线按 system 投影");
            InboundSourceView::System
        }
    }
}

/// 有身份的那几档缺 id：线上没有「缺身份」的形状，落 system 并留痕
fn missing_identity(kind: &str) -> InboundSourceView {
    tracing::warn!(kind, "入站来源缺身份（id），出线按 system 投影");
    InboundSourceView::System
}

// ─── 一轮的收尾事实 ─────────────────────────────────────────────

/// 一次 Run 的终态事实：三个字段一一对应
pub(crate) fn run_ended_view(run: &wem_agent::agent::runtime::RunEnded) -> RunEnded {
    let wem_agent::agent::runtime::RunEnded { outcome, error, at } = run;
    RunEnded {
        outcome: run_outcome_view(*outcome),
        error: error.clone(),
        at: at.clone(),
    }
}

/// 终态三档一一对应
pub(crate) fn run_outcome_view(outcome: wem_agent::agent::runtime::RunOutcome) -> RunOutcome {
    match outcome {
        wem_agent::agent::runtime::RunOutcome::Completed => RunOutcome::Completed,
        wem_agent::agent::runtime::RunOutcome::Cancelled => RunOutcome::Cancelled,
        wem_agent::agent::runtime::RunOutcome::Failed => RunOutcome::Failed,
    }
}

#[cfg(test)]
mod tests {
    /// 入站来源：种类名查表出线，身份（任务 id / 另一个 agent 的 id 与名字）
    /// 原样带到线上——不是空串
    #[test]
    fn inbound_sources_reach_the_wire_with_their_identity() {
        use wem_agent::agent::sessions::InboundSource as SessionSource;
        use wem_protocol::wire::agent::run::InboundSourceView;

        let cases = [
            (
                SessionSource::Task { id: "bg-1".into() },
                InboundSourceView::Task { id: "bg-1".into() },
            ),
            (
                SessionSource::TaskProgress { id: "bg-1".into() },
                InboundSourceView::TaskProgress { id: "bg-1".into() },
            ),
            (
                SessionSource::SubAgent {
                    id: "sub-1".into(),
                    name: "worker".into(),
                },
                InboundSourceView::SubAgent {
                    id: "sub-1".into(),
                    name: "worker".into(),
                },
            ),
            (SessionSource::User, InboundSourceView::User),
            (SessionSource::Timer, InboundSourceView::Timer),
            (SessionSource::System, InboundSourceView::System),
        ];
        for (source, expected) in cases {
            let origin = wem_agent::agent::inbox::InputOrigin {
                kind: source.kind().to_string(),
                id: source.id().map(str::to_string),
                display_name: source.display_name().map(str::to_string),
            };
            assert_eq!(super::inbound_source_view(&origin), expected);
        }
    }
}
