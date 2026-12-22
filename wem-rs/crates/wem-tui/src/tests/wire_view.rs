//! 线上对象的投影（测试替身专用）
//!
//! MemoryDaemon 扮演的是 daemon 的角色：内核给的是消息记录与内核侧读模型，
//! 客户端要的是线上形状。正式实现里这一步在 wem-daemon/src/api/wire/projection.rs；
//! 那里属于服务端进程，TUI 不依赖它，所以替身自己翻一遍——两处形状必须一致，
//! 改了线上字段两处都要跟着改。

use wem_agent::agent::context::ContextView;
use wem_agent::agent::message::AgentMessage;
use wem_agent::agent::sessions::session::{AgentView, SessionView};
use wem_agent::agent::tools::question::Question;
use wem_agent::repo::session_repo::{HistoryEntry, HistoryPage};

use wem_protocol::settings::ThinkingLevelConfig;
use wem_protocol::wire::agent::config::{AgentConfigView, ThinkingSourceView};
use wem_protocol::wire::agent::context::{
    CompactStatus, ContextEntryStatsView, ContextEntryView, ContextRuntimeView, ContextSnapshot,
    ContextTokenUsageView, ContextToolDefinitionView, ContextToolSetView, ContextUsageSampleView,
};
use wem_protocol::wire::agent::event::{AgentRunStateView, QuestionOptionView, UserQuestionView};
use wem_protocol::wire::agent::model::ModelEntryView;

use wem_protocol::wire::agent::agent_kind::AgentKind;
use wem_protocol::wire::agent::pending::{PendingApprovalSnapshot, PendingQuestionSnapshot};
use wem_protocol::wire::agent::permission::{
    ApprovalDecisionView, BehaviorView, DecisionReasonView, PermissionRuleView,
    PermissionSnapshotView, RuleSourceView, RuleUpdateView, RuleValueView,
};
use wem_protocol::wire::agent::rewind::{RewindPointKind, RewindPointView};
use wem_protocol::wire::agent::run::{QueuedInputView, RunEnded, RunOutcome};
use wem_protocol::wire::agent::session::{
    CreateSessionRequest, RosterEntryView, SessionRosterView, SessionSnapshot, SessionSummary,
};
use wem_protocol::wire::agent::snapshot::AgentUsageSnapshotView;
use wem_protocol::wire::agent::snapshot::{
    AgentHistoryEntryView, AgentHistoryPageView, AgentSnapshotView, TaskOutputResultView,
};
use wem_protocol::wire::agent::stats::StatsSnapshot;
use wem_protocol::{
    ContentBlockView, MessageKind, MessageSenderView, MessageView, ToolArtifactRefView,
};

pub(crate) fn message_view(message: &AgentMessage) -> MessageView {
    let (sender, kind, content) = message.parts();
    let sender = MessageSenderView::new(sender.as_str());
    let blocks = content.iter().map(block_view).collect::<Vec<_>>();
    match kind {
        wem_agent::agent::message::MessageKind::User => MessageView::user_blocks(sender, blocks),
        wem_agent::agent::message::MessageKind::Assistant => {
            MessageView::assistant_blocks(sender, blocks)
        }
        wem_agent::agent::message::MessageKind::ToolResult => {
            MessageView::tool_results(sender, blocks)
        }
        wem_agent::agent::message::MessageKind::Environment => {
            MessageView::environment(text_of(&blocks))
        }
        wem_agent::agent::message::MessageKind::Compact => {
            MessageView::compact(sender, text_of(&blocks))
        }
        wem_agent::agent::message::MessageKind::Notice => {
            MessageView::notice(sender, text_of(&blocks))
        }
        wem_agent::agent::message::MessageKind::Custom(label) => match business_kind_view(label) {
            MessageKind::SubAgent => MessageView::sub_agent(sender, text_of(&blocks)),
            _ => MessageView::notice(sender, text_of(&blocks)),
        },
    }
}

fn block_view(block: &wem_agent_core::model::vocabulary::ContentBlock) -> ContentBlockView {
    match block {
        wem_agent_core::model::vocabulary::ContentBlock::Text { text } => {
            ContentBlockView::Text { text: text.clone() }
        }
        wem_agent_core::model::vocabulary::ContentBlock::Thinking { text, signature } => {
            ContentBlockView::Thinking {
                text: text.clone(),
                signature: signature.clone(),
            }
        }
        wem_agent_core::model::vocabulary::ContentBlock::ToolUse { id, name, input } => {
            ContentBlockView::ToolUse {
                id: id.clone(),
                name: name.clone(),
                input: input.clone(),
            }
        }
        wem_agent_core::model::vocabulary::ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
            artifact,
            task_id,
        } => ContentBlockView::ToolResult {
            tool_use_id: tool_use_id.clone(),
            content: content.iter().map(block_view).collect(),
            is_error: *is_error,
            artifact: artifact.as_ref().map(|artifact| {
                let wem_agent_core::model::vocabulary::ToolArtifactRef {
                    path,
                    original_bytes,
                } = artifact;
                ToolArtifactRefView {
                    path: path.clone(),
                    original_bytes: *original_bytes,
                }
            }),
            task_id: task_id.clone(),
        },
        wem_agent_core::model::vocabulary::ContentBlock::Image { path } => {
            ContentBlockView::Image { path: path.clone() }
        }
    }
}

fn kind_view(kind: &wem_agent::agent::message::MessageKind) -> MessageKind {
    match kind {
        wem_agent::agent::message::MessageKind::User => MessageKind::User,
        wem_agent::agent::message::MessageKind::Assistant => MessageKind::Assistant,
        wem_agent::agent::message::MessageKind::ToolResult => MessageKind::ToolResult,
        wem_agent::agent::message::MessageKind::Environment => MessageKind::Environment,
        wem_agent::agent::message::MessageKind::Compact => MessageKind::Compact,
        wem_agent::agent::message::MessageKind::Notice => MessageKind::Notice,
        wem_agent::agent::message::MessageKind::Custom(label) => business_kind_view(label),
    }
}

/// 业务自己的消息记录标签 → 线上那一档（与 daemon 的投影同一张表）
fn business_kind_view(label: &str) -> MessageKind {
    match label {
        wem_agent::agent::message_label::SUB_AGENT_REPORT => MessageKind::SubAgent,
        _ => MessageKind::Notice,
    }
}

fn text_of(blocks: &[ContentBlockView]) -> String {
    let mut text = String::new();
    for block in blocks {
        match block {
            ContentBlockView::Text { text: part } => text.push_str(part),
            other => panic!("文本类消息里出现非正文块: {other:?}"),
        }
    }
    text
}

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

pub(crate) fn agent_view(view: &AgentView) -> AgentSnapshotView {
    let AgentView {
        session_id,
        agent_id,
        kind,
        parent,
        name,
        summary,
        run_state,
        config,
        thinking: _,
        thinking_levels: _,
        history,
        stream_epoch,
        last_seq,
        pending_approval,
        pending_question,
        usage,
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
        config: agent_config_view(config),
        history: history_page_view(history),
        stream_epoch: stream_epoch.clone(),
        last_seq: *last_seq,
        resumed_from: None,
        pending_approval: pending_approval.as_ref().map(approval_view),
        pending_question: pending_question.as_ref().map(question_request_view),
        usage: usage_view(usage),
        last_run: last_run.as_ref().map(run_ended_view),
    }
}

pub(crate) fn session_view(view: &SessionView) -> SessionSnapshot {
    let SessionView {
        session_id,
        folder,
        roster,
        queued_inputs,
        main_agent,
    } = view;
    SessionSnapshot {
        session_id: session_id.clone(),
        folder: folder.clone(),
        roster: roster_view(roster),
        queued_inputs: queued_inputs.iter().map(queued_input_view).collect(),
        main_agent: agent_view(main_agent),
    }
}

pub(crate) fn roster_entry_view(
    entry: &wem_agent::agent::sessions::session::RosterEntry,
) -> RosterEntryView {
    let wem_agent::agent::sessions::session::RosterEntry {
        id,
        agent_id,
        name,
        summary,
        status,
        model,
        thinking,
        thinking_levels,
        running_tasks,
        started_at,
        finished_at,
        exit_code,
        readiness,
    } = entry;
    RosterEntryView {
        id: id.clone(),
        agent_id: agent_id.clone(),
        name: name.clone(),
        summary: summary.clone(),
        status: roster_status_view(status),
        model: model.clone(),
        thinking: thinking_level_config(thinking.level),
        thinking_source: thinking_source_view(thinking),
        thinking_levels: thinking_levels
            .iter()
            .map(|level| thinking_level_config(*level))
            .collect(),
        running_tasks: *running_tasks,
        started_at: started_at.clone(),
        finished_at: finished_at.clone(),
        exit_code: *exit_code,
        readiness: readiness.iter().map(readiness_finding_view).collect(),
    }
}

/// 自检发现：域形状 → 线上形状（与 daemon 的投影同一份对应关系）
fn readiness_finding_view(
    finding: &wem_agent::agent::assembly::Finding,
) -> wem_protocol::wire::agent::session::ReadinessFindingView {
    use wem_agent::agent::assembly::Level;
    use wem_protocol::wire::agent::session::ReadinessLevelView as Wire;
    wem_protocol::wire::agent::session::ReadinessFindingView {
        level: match finding.level {
            Level::Error => Wire::Error,
            Level::Warning => Wire::Warning,
        },
        message: finding.message.clone(),
    }
}

/// 执行单元状态：域枚举 → 线上枚举（与 daemon 的投影同一份对应关系）
fn roster_status_view(
    status: &wem_agent::agent::sessions::session::RosterStatus,
) -> wem_protocol::wire::agent::session::RosterStatus {
    use wem_agent::agent::sessions::session::RosterStatus as Domain;
    use wem_protocol::wire::agent::session::RosterStatus as Wire;
    match status {
        Domain::Idle => Wire::Idle,
        Domain::Running => Wire::Running,
        Domain::WaitingForUser => Wire::WaitingForUser,
        Domain::Cancelling => Wire::Cancelling,
        Domain::Hibernated => Wire::Hibernated,
        Domain::Done => Wire::Done,
        Domain::Failed => Wire::Failed,
        Domain::Cancelled => Wire::Cancelled,
        Domain::TimedOut => Wire::TimedOut,
    }
}

pub(crate) fn roster_view(
    roster: &wem_agent::agent::sessions::session::SessionRoster,
) -> SessionRosterView {
    let wem_agent::agent::sessions::session::SessionRoster {
        main_agent,
        sub_agents,
        tasks,
    } = roster;
    SessionRosterView {
        main_agent: roster_entry_view(main_agent),
        sub_agents: sub_agents.iter().map(roster_entry_view).collect(),
        tasks: tasks.iter().map(roster_entry_view).collect(),
    }
}

fn approval_view(request: &wem_agent::agent::runtime::ApprovalRequest) -> PendingApprovalSnapshot {
    let wem_agent::agent::runtime::ApprovalRequest {
        approval_id,
        tool_name,
        args,
        message,
        reason,
        suggestions,
    } = request;
    PendingApprovalSnapshot {
        approval_id: approval_id.clone(),
        tool_name: tool_name.clone(),
        args: args.clone(),
        message: message.clone(),
        reason: decision_reason_view(reason),
        suggestions: suggestions.iter().map(rule_update_view).collect(),
    }
}

fn question_request_view(
    request: &wem_agent::agent::runtime::QuestionRequest,
) -> PendingQuestionSnapshot {
    let wem_agent::agent::runtime::QuestionRequest {
        questions,
        auto_resolution_ms,
    } = request;
    PendingQuestionSnapshot {
        questions: questions.iter().map(user_question_view).collect(),
        auto_resolution_ms: *auto_resolution_ms,
    }
}

pub(crate) fn user_question_view(question: &Question) -> UserQuestionView {
    let Question {
        id,
        header,
        question,
        detail,
        options,
        multi_select,
    } = question;
    UserQuestionView {
        id: id.clone(),
        header: header.clone(),
        question: question.clone(),
        detail: detail.clone(),
        options: options
            .iter()
            .map(|option| QuestionOptionView {
                label: option.label.clone(),
                description: option.description.clone(),
            })
            .collect(),
        multi_select: *multi_select,
    }
}

pub(crate) fn context_view(
    view: &ContextView,
    session_id: &str,
    agent_id: &str,
) -> ContextSnapshot {
    let ContextView {
        model,
        context,
        stats,
        usage,
    } = view;
    let wem_agent_core::agent::runtime::UsageSamples {
        used,
        max,
        compact,
        system_tokens,
        tools_tokens,
        runtime_tokens,
        messages_tokens,
        by_kind: _,
        tools_over_budget,
        last_usage,
        recent_usage,
    } = usage;
    // 线上形状把 system 与工具声明也排成条目；内核里它们是字段，固定最前两位
    let mut entries: Vec<ContextEntryView> = Vec::with_capacity(context.entries.len() + 2);
    entries.push(ContextEntryView::System(context.system.clone()));
    entries.push(tool_set_view(&context.tool_set));
    entries.extend(context.entries.iter().map(context_entry_view));
    ContextSnapshot {
        session_id: session_id.to_string(),
        agent_id: agent_id.to_string(),
        model: model.clone(),
        entries,
        stats: ContextEntryStatsView {
            environment_count: stats.environment_count,
            message_count: stats.message_count,
            message_by_kind: stats
                .by_kind
                .iter()
                .map(|(kind, count)| (kind_view(kind), *count))
                .collect(),
            message_by_sender: stats.by_sender.clone(),
        },
        tokens: ContextTokenUsageView {
            system: *system_tokens,
            tools: *tools_tokens,
            runtime: *runtime_tokens,
            messages: *messages_tokens,
            total: *used,
            budget: *max,
            tools_over_budget: *tools_over_budget,
        },
        compact: compact_view(*compact),
        last_usage: last_usage.as_ref().map(usage_sample_view),
        recent_usage: recent_usage.iter().map(usage_sample_view).collect(),
    }
}

fn compact_view(status: wem_agent_core::agent::runtime::CompactStatus) -> CompactStatus {
    match status {
        wem_agent_core::agent::runtime::CompactStatus::Idle => CompactStatus::Idle,
        wem_agent_core::agent::runtime::CompactStatus::Running => CompactStatus::Running,
        wem_agent_core::agent::runtime::CompactStatus::Pending => CompactStatus::Pending,
    }
}

fn usage_sample_view(
    sample: &wem_agent_core::agent::runtime::UsageSample,
) -> ContextUsageSampleView {
    let wem_agent_core::agent::runtime::UsageSample {
        input_tokens,
        output_tokens,
        cached_input_tokens,
        cache_creation_input_tokens,
        context_used,
        context_budget_tokens,
        system_tokens,
        tools_tokens,
        runtime_tokens,
        messages_tokens,
    } = sample;
    ContextUsageSampleView {
        input_tokens: *input_tokens,
        output_tokens: *output_tokens,
        cached_input_tokens: *cached_input_tokens,
        cache_creation_input_tokens: *cache_creation_input_tokens,
        context_used: *context_used,
        context_budget_tokens: *context_budget_tokens,
        system_tokens: *system_tokens,
        tools_tokens: *tools_tokens,
        runtime_tokens: *runtime_tokens,
        messages_tokens: *messages_tokens,
    }
}

pub(crate) fn stats_view(snapshot: &wem_agent::agent::stats::StatsSnapshot) -> StatsSnapshot {
    let wem_agent::agent::stats::StatsSnapshot {
        total_steps,
        total_tokens_in,
        total_tokens_out,
        completed,
        errors,
        cancelled,
        tools,
    } = snapshot;
    StatsSnapshot {
        total_steps: *total_steps,
        total_tokens_in: *total_tokens_in,
        total_tokens_out: *total_tokens_out,
        completed: *completed,
        errors: *errors,
        cancelled: *cancelled,
        tools: tools
            .iter()
            .map(|(name, stat)| (name.clone(), stat.calls, stat.errors))
            .collect(),
    }
}

pub(crate) fn session_summary_view(
    summary: &wem_agent::repo::session_repo::SessionSummary,
) -> SessionSummary {
    let wem_agent::repo::session_repo::SessionSummary {
        id,
        title,
        updated_at,
        message_count,
        folder,
    } = summary;
    SessionSummary {
        id: id.clone(),
        title: title.clone(),
        updated_at: updated_at.clone(),
        message_count: *message_count,
        folder: folder.clone(),
    }
}

pub(crate) fn task_output_view(output: Option<&str>) -> TaskOutputResultView {
    TaskOutputResultView {
        output: output.unwrap_or_default().to_string(),
        has_output: output.is_some(),
    }
}

// ─── 身份、配置、运行事实与权限 ─────────────────────────────────

pub(crate) fn agent_kind_view(kind: wem_agent::agent::AgentKind) -> AgentKind {
    match kind {
        wem_agent::agent::AgentKind::Main => AgentKind::Main,
        wem_agent::agent::AgentKind::Sub => AgentKind::Sub,
    }
}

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

/// 一个 agent 的配置 → 线上配置：模型与会话级思考档位都是配置里的写法（None = 跟随下层）
fn agent_config_view(config: &wem_agent::agent::config::AgentConfig) -> AgentConfigView {
    let wem_agent::agent::config::AgentConfig {
        model,
        thinking,
        enabled_sources,
        ..
    } = config;
    AgentConfigView {
        model: model.clone(),
        thinking: thinking.map(thinking_level_config),
        enabled_sources: enabled_sources.clone(),
    }
}

/// 思考档位：域枚举 → 线上枚举（一一对应，与 daemon 的 outbound::thinking_level_config 同一份）
fn thinking_level_config(level: wem_agent_core::model::ThinkingLevel) -> ThinkingLevelConfig {
    use wem_agent_core::model::ThinkingLevel as Domain;
    match level {
        Domain::Off => ThinkingLevelConfig::Off,
        Domain::Low => ThinkingLevelConfig::Low,
        Domain::Medium => ThinkingLevelConfig::Medium,
        Domain::High => ThinkingLevelConfig::High,
    }
}

/// 生效档位 → 线上的来源五档：被夹过的一律出 clamped，没夹过按选中的那一层
fn thinking_source_view(
    thinking: &wem_agent::agent::config::EffectiveThinking,
) -> ThinkingSourceView {
    use wem_agent::agent::config::ThinkingLayer as Layer;
    if thinking.is_clamped() {
        return ThinkingSourceView::Clamped;
    }
    match thinking.layer {
        Layer::Session => ThinkingSourceView::Session,
        Layer::Model => ThinkingSourceView::Model,
        Layer::Endpoint => ThinkingSourceView::Endpoint,
        Layer::Global => ThinkingSourceView::Global,
    }
}

fn run_ended_view(run: &wem_agent::agent::runtime::RunEnded) -> RunEnded {
    let wem_agent::agent::runtime::RunEnded { outcome, error, at } = run;
    RunEnded {
        outcome: match outcome {
            wem_agent::agent::runtime::RunOutcome::Completed => RunOutcome::Completed,
            wem_agent::agent::runtime::RunOutcome::Cancelled => RunOutcome::Cancelled,
            wem_agent::agent::runtime::RunOutcome::Failed => RunOutcome::Failed,
        },
        error: error.clone(),
        at: at.clone(),
    }
}

fn queued_input_view(input: &wem_agent_core::agent::inbox::PendingMessage) -> QueuedInputView {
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

fn usage_view(samples: &wem_agent_core::agent::runtime::UsageSamples) -> AgentUsageSnapshotView {
    AgentUsageSnapshotView {
        input_tokens: samples.last_usage.map(|usage| usage.input_tokens),
        output_tokens: samples.last_usage.map(|usage| usage.output_tokens),
        cached_input_tokens: samples.last_usage.map(|usage| usage.cached_input_tokens),
        cache_creation_input_tokens: samples
            .last_usage
            .map(|usage| usage.cache_creation_input_tokens),
        context_used: samples.used,
        context_max: samples.max,
    }
}

fn rule_value_view(value: &wem_agent::agent::permission::RuleValue) -> RuleValueView {
    let wem_agent::agent::permission::RuleValue {
        tool_name,
        rule_content,
    } = value;
    RuleValueView {
        tool_name: tool_name.clone(),
        rule_content: rule_content.clone(),
    }
}

fn rule_source_view(source: wem_agent::agent::permission::RuleSource) -> RuleSourceView {
    match source {
        wem_agent::agent::permission::RuleSource::Global => RuleSourceView::Global,
        wem_agent::agent::permission::RuleSource::Folder => RuleSourceView::Folder,
        wem_agent::agent::permission::RuleSource::Session => RuleSourceView::Session,
    }
}

fn behavior_view(behavior: wem_agent::agent::permission::Behavior) -> BehaviorView {
    match behavior {
        wem_agent::agent::permission::Behavior::Allow => BehaviorView::Allow,
        wem_agent::agent::permission::Behavior::Deny => BehaviorView::Deny,
        wem_agent::agent::permission::Behavior::Ask => BehaviorView::Ask,
    }
}

fn permission_rule_view(rule: &wem_agent::agent::permission::PermissionRule) -> PermissionRuleView {
    let wem_agent::agent::permission::PermissionRule {
        source,
        behavior,
        value,
    } = rule;
    PermissionRuleView {
        source: rule_source_view(*source),
        behavior: behavior_view(*behavior),
        value: rule_value_view(value),
    }
}

fn decision_reason_view(
    reason: &wem_agent::agent::permission::DecisionReason,
) -> DecisionReasonView {
    match reason {
        wem_agent::agent::permission::DecisionReason::Rule { rule } => DecisionReasonView::Rule {
            rule: permission_rule_view(rule),
        },
        wem_agent::agent::permission::DecisionReason::SafetyCheck { reason } => {
            DecisionReasonView::SafetyCheck {
                reason: reason.clone(),
            }
        }
        wem_agent::agent::permission::DecisionReason::Hook { reason } => DecisionReasonView::Hook {
            reason: reason.clone(),
        },
        wem_agent::agent::permission::DecisionReason::ConfigError { detail } => {
            DecisionReasonView::ConfigError {
                detail: detail.clone(),
            }
        }
        wem_agent::agent::permission::DecisionReason::Forbid { reason } => {
            DecisionReasonView::Forbid {
                reason: reason.clone(),
            }
        }
        wem_agent::agent::permission::DecisionReason::Bypass => DecisionReasonView::Bypass,
        wem_agent::agent::permission::DecisionReason::Default => DecisionReasonView::Default,
    }
}

fn rule_update_view(update: &wem_agent::agent::permission::RuleUpdate) -> RuleUpdateView {
    match update {
        wem_agent::agent::permission::RuleUpdate::AddRules {
            destination,
            rules,
            behavior,
        } => RuleUpdateView::AddRules {
            destination: rule_source_view(*destination),
            rules: rules.iter().map(rule_value_view).collect(),
            behavior: behavior_view(*behavior),
        },
        wem_agent::agent::permission::RuleUpdate::RemoveRules {
            destination,
            rules,
            behavior,
        } => RuleUpdateView::RemoveRules {
            destination: rule_source_view(*destination),
            rules: rules.iter().map(rule_value_view).collect(),
            behavior: behavior_view(*behavior),
        },
    }
}

pub(crate) fn permission_snapshot_view(
    snapshot: &wem_agent::agent::permission::PermissionSnapshot,
) -> PermissionSnapshotView {
    let wem_agent::agent::permission::PermissionSnapshot { bypass, rules } = snapshot;
    PermissionSnapshotView {
        bypass: *bypass,
        rules: rules.iter().map(permission_rule_view).collect(),
    }
}

pub(crate) fn rewind_point_view(
    point: &wem_agent::repo::session_repo::RewindPoint,
) -> RewindPointView {
    let wem_agent::repo::session_repo::RewindPoint {
        id,
        kind,
        created_at,
        label,
        snapshot_point,
        files,
    } = point;
    RewindPointView {
        id: id.clone(),
        kind: match kind {
            wem_agent::repo::session_repo::RewindPointKind::UserMessage => {
                RewindPointKind::UserMessage
            }
            wem_agent::repo::session_repo::RewindPointKind::AssistantMessage => {
                RewindPointKind::AssistantMessage
            }
        },
        created_at: created_at.clone(),
        label: label.clone(),
        snapshot_point: snapshot_point.clone(),
        files: files.clone(),
    }
}

// ─── 请求方向：线上词汇 → 内核词汇 ──────────────────────────────

pub(crate) fn agent_config_from_request(
    request: CreateSessionRequest,
) -> wem_agent::agent::config::AgentConfig {
    let CreateSessionRequest {
        model,
        temperature,
        system_prompt,
        folder,
        allowed_tools,
        global,
        thinking,
        enabled_sources,
    } = request;
    let mut config = wem_agent::agent::config::AgentConfig::default();
    if let Some(model) = model {
        config.model = model;
    }
    if let Some(temperature) = temperature {
        config.temperature = Some(temperature);
    }
    if let Some(prompt) = system_prompt {
        config.system_prompt_override = (!prompt.is_empty()).then_some(prompt);
    }
    if let Some(folder) = folder {
        config.working_dir = std::path::PathBuf::from(folder);
    }
    if let Some(tools) = allowed_tools {
        config.allowed_tools = tools;
    }
    if global.unwrap_or(false) {
        config.is_global = true;
    }
    config.thinking = thinking.map(thinking_level);
    if let Some(sources) = enabled_sources {
        config.enabled_sources = sources;
    }
    config
}

/// 思考档位：线上枚举 → 领域枚举（一一对应，与 daemon 的解参数同一份）
pub(crate) fn thinking_level(level: ThinkingLevelConfig) -> wem_agent_core::model::ThinkingLevel {
    use wem_agent_core::model::ThinkingLevel as Domain;
    match level {
        ThinkingLevelConfig::Off => Domain::Off,
        ThinkingLevelConfig::Low => Domain::Low,
        ThinkingLevelConfig::Medium => Domain::Medium,
        ThinkingLevelConfig::High => Domain::High,
    }
}

/// 模型清单条目：内核的 ModelChoice → 线上形状（与 daemon 的投影同一份）
pub(crate) fn model_entry_view(choice: &wem_agent::agent::catalog::ModelChoice) -> ModelEntryView {
    ModelEntryView {
        model: choice.model.clone(),
        thinking: thinking_level_config(choice.thinking),
        thinking_levels: choice
            .thinking_levels
            .iter()
            .map(|level| thinking_level_config(*level))
            .collect(),
    }
}

pub(crate) fn delivery_timing(
    mode: wem_protocol::wire::agent::run::DeliveryMode,
) -> wem_agent::agent::inbox::DeliveryTiming {
    match mode {
        wem_protocol::wire::agent::run::DeliveryMode::Steer => {
            wem_agent::agent::inbox::DeliveryTiming::NextStep
        }
        wem_protocol::wire::agent::run::DeliveryMode::FollowUp => {
            wem_agent::agent::inbox::DeliveryTiming::NextTurn
        }
    }
}

pub(crate) fn approval_decision(
    decision: ApprovalDecisionView,
) -> wem_agent::agent::permission::ApprovalDecision {
    use wem_agent::agent::permission::ApprovalDecision as Kernel;
    let rule = |value: wem_protocol::wire::agent::permission::RuleValueView| {
        let wem_protocol::wire::agent::permission::RuleValueView {
            tool_name,
            rule_content,
        } = value;
        wem_agent::agent::permission::RuleValue {
            tool_name,
            rule_content,
        }
    };
    match decision {
        ApprovalDecisionView::AllowOnce => Kernel::AllowOnce,
        ApprovalDecisionView::AllowAlways { rule: value } => {
            Kernel::AllowAlways { rule: rule(value) }
        }
        ApprovalDecisionView::Deny => Kernel::Deny,
        ApprovalDecisionView::DenyAlways { rule: value } => {
            Kernel::DenyAlways { rule: rule(value) }
        }
    }
}

pub(crate) fn user_context(
    context: wem_protocol::wire::agent::context::UserContextView,
) -> wem_agent_core::agent::runtime::UserContext {
    let wem_protocol::wire::agent::context::UserContextView { ide_context } = context;
    wem_agent_core::agent::runtime::UserContext { ide_context }
}

fn context_entry_view(entry: &wem_agent_core::agent::runtime::ContextEntry) -> ContextEntryView {
    match entry {
        wem_agent_core::agent::runtime::ContextEntry::Runtime { initial, content } => {
            ContextEntryView::Runtime(ContextRuntimeView {
                initial: *initial,
                content: content.clone(),
            })
        }
        wem_agent_core::agent::runtime::ContextEntry::Message(message) => {
            ContextEntryView::Message(message_view(message))
        }
    }
}

/// 工具声明 → 线上条目（与 daemon 的投影同一份形状）
fn tool_set_view(tool_set: &wem_agent::agent::tools::AgentToolSet) -> ContextEntryView {
    ContextEntryView::ToolSet(ContextToolSetView {
        generation: tool_set.generation(),
        deferred_sources: tool_set.deferred_source_ids().to_vec(),
        tools: tool_set
            .defs()
            .iter()
            .map(|tool| ContextToolDefinitionView {
                name: tool.name.clone(),
                description: tool.description.clone(),
                input_schema: tool.input_schema.clone(),
            })
            .collect(),
    })
}
