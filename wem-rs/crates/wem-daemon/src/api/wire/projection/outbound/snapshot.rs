//! 成员的投影：AgentView → 成员快照（含历史页、用量、当前运行状态）。
//!
//! 快照里挂着的审批/提问走 pending、配置走 config、消息走 message、运行收尾走 run。

use wem_agent::agent::sessions::session::AgentView;
use wem_agent::repo::session_repo::{HistoryEntry, HistoryPage};

use wem_protocol::wire::agent::agent_kind::AgentKind;
use wem_protocol::wire::agent::event::AgentRunStateView;
use wem_protocol::wire::agent::snapshot::{
    AgentHistoryEntryView, AgentHistoryPageView, AgentSnapshotView, AgentUsageSnapshotView,
};

use super::config::agent_config_view;
use super::message::message_view;
use super::pending::{approval_view, question_request_view};
use super::run::run_ended_view;

// ─── 历史页 ─────────────────────────────────────────────────────

pub(crate) fn history_page_view(page: &HistoryPage) -> AgentHistoryPageView {
    let HistoryPage {
        entries,
        next_cursor,
    } = page;
    AgentHistoryPageView {
        entries: entries.iter().map(history_entry_view).collect(),
        next_cursor: next_cursor.clone(),
    }
}

fn history_entry_view(entry: &HistoryEntry) -> AgentHistoryEntryView {
    match entry {
        HistoryEntry::Message { seq, message } => AgentHistoryEntryView::Message {
            seq: *seq,
            message: message_view(message),
        },
        HistoryEntry::CompactBoundary { seq } => {
            AgentHistoryEntryView::CompactBoundary { seq: *seq }
        }
        HistoryEntry::Cleared { seq } => AgentHistoryEntryView::Cleared { seq: *seq },
        HistoryEntry::Rewound {
            seq,
            target_seq,
            reason,
        } => AgentHistoryEntryView::Rewound {
            seq: *seq,
            target_seq: *target_seq,
            reason: reason.clone(),
        },
        HistoryEntry::RunEnded { seq, run } => AgentHistoryEntryView::RunEnded {
            seq: *seq,
            run: run_ended_view(run),
        },
    }
}

// ─── 成员快照 ───────────────────────────────────────────────────

pub(crate) fn agent_view(view: &AgentView) -> AgentSnapshotView {
    let AgentView {
        session_id,
        agent_id,
        kind,
        parent,
        name,
        summary,
        run_state,
        settings,
        thinking: _,
        thinking_levels: _,
        history,
        stream_epoch,
        last_seq,
        pending_approval,
        pending_question,
        context_report,
        last_run,
    } = view;
    AgentSnapshotView {
        session_id: session_id.clone(),
        agent_id: agent_id.clone(),
        kind: agent_kind_view(*kind),
        parent: parent.clone(),
        name: name.clone(),
        summary: summary.clone(),
        run_state: run_state.map(run_state_view),
        config: agent_config_view(settings),
        history: history_page_view(history),
        stream_epoch: stream_epoch.clone(),
        last_seq: *last_seq,
        // 续传只在订阅那一刻才知道：由订阅侧填
        resumed_from: None,
        pending_approval: pending_approval.as_ref().map(approval_view),
        pending_question: pending_question.as_ref().map(question_request_view),
        usage: usage_view(context_report),
        last_run: last_run.as_ref().map(run_ended_view),
    }
}

/// 角色两档一一对应
fn agent_kind_view(kind: wem_agent::agent::AgentKind) -> AgentKind {
    match kind {
        wem_agent::agent::AgentKind::Main => AgentKind::Main,
        wem_agent::agent::AgentKind::Sub => AgentKind::Sub,
    }
}

/// 运行状态五档一一对应
fn run_state_view(state: wem_agent::agent::runtime::AgentRunState) -> AgentRunStateView {
    match state {
        wem_agent::agent::runtime::AgentRunState::Idle => AgentRunStateView::Idle,
        wem_agent::agent::runtime::AgentRunState::Running => AgentRunStateView::Running,
        wem_agent::agent::runtime::AgentRunState::WaitingForUser => {
            AgentRunStateView::WaitingForUser
        }
        wem_agent::agent::runtime::AgentRunState::Settled => AgentRunStateView::Settled,
        wem_agent::agent::runtime::AgentRunState::Error => AgentRunStateView::Error,
    }
}

/// 上下文报告 → 线上快照的用量：只出六个数（最近一次上报与占用、预算）。分段、
/// 采样历史与压缩状态在 agent.context 的快照里，这里不带
fn usage_view(report: &wem_agent_core::agent::runtime::ContextReport) -> AgentUsageSnapshotView {
    AgentUsageSnapshotView {
        // 没有样本就是 null：不拿 0 冒充一次测量（界面据此不显示数字）
        input_tokens: report.recent_usage.last().map(|usage| usage.input_tokens),
        output_tokens: report.recent_usage.last().map(|usage| usage.output_tokens),
        cached_input_tokens: report
            .recent_usage
            .last()
            .map(|usage| usage.cached_input_tokens),
        cache_creation_input_tokens: report
            .recent_usage
            .last()
            .map(|usage| usage.cache_creation_input_tokens),
        context_used: report.used.total,
        context_max: report.budget_tokens,
    }
}
