//! 出线投影：内核对象 → 线上对象。两边定义的分工与写法见 mod.rs。
//!
//! 入线方向在 inbound.rs，事件方向在 events.rs。

use wem_agent::agent::context::ContextView;
use wem_agent::agent::message::AgentMessage;
use wem_agent::agent::message_label;
use wem_agent::agent::sessions::session::{AgentView, SessionMetadata, SessionView};
use wem_agent::agent::tools::question::Question;
use wem_agent::repo::session_repo::{HistoryEntry, HistoryPage};

use wem_protocol::wire::agent::audio::{ActiveBackendView, AudioStatus};
use wem_protocol::wire::agent::config::{AgentConfigView, ThinkingLevelView, ThinkingSourceView};
use wem_protocol::wire::agent::context::{
    CompactStatus, ContextEntryStatsView, ContextEntryView, ContextRuntimeView, ContextSnapshot,
    ContextTokenUsageView, ContextToolDefinitionView, ContextToolSetView, ContextUsageSampleView,
};
use wem_protocol::wire::agent::event::{AgentRunStateView, QuestionOptionView, UserQuestionView};
use wem_protocol::wire::agent::files::{
    DirectoryEntryView, DirectoryListingView, FileContentView, FileWriteConflictView,
    FileWriteOutcome,
};
use wem_protocol::wire::agent::kind::AgentKind;
use wem_protocol::wire::agent::pending::{PendingApprovalSnapshot, PendingQuestionSnapshot};
use wem_protocol::wire::agent::permission::{
    BehaviorView, DecisionReasonView, PermissionRuleView, PermissionSnapshotView, RuleSourceView,
    RuleUpdateView, RuleValueView,
};
use wem_protocol::wire::agent::rewind::{RewindPointKind, RewindPointView};
use wem_protocol::wire::agent::run::{
    DeliveryMode, InboundSourceView, QueuedInputView, RunEnded, RunOutcome,
};
use wem_protocol::wire::agent::session::{
    ReadinessFindingView, ReadinessLevelView, RosterEntryView, RosterStatus,
    SessionMetadataNotification, SessionRosterView, SessionSnapshot, SessionSummary,
};
use wem_protocol::wire::agent::snapshot::AgentUsageSnapshotView;
use wem_protocol::wire::agent::snapshot::{
    AgentHistoryEntryView, AgentHistoryPageView, AgentSnapshotView, TaskOutputResultView,
};
use wem_protocol::wire::agent::stats::StatsSnapshot;
use wem_protocol::wire::knowledge::{
    AssetsPutResult, BlockLookupView, BlockNodeView, DocTreeView, DocumentSnapshot,
    DocumentSummary, SearchHitView,
};
use wem_protocol::{
    ContentBlockView, MessageKind, MessageSenderView, MessageView, ToolArtifactRefView,
};

// ─── 消息 ───────────────────────────────────────────────────────

/// 一条消息记录 → 线上消息。种类在两边各有一份，这里用内核那一份做 match，
/// 每一档走线上那一档自己的构造入口：种类与内容块的搭配仍由接口对象把关。
pub(crate) fn message_view(message: &AgentMessage) -> MessageView {
    // 三个部件一次取齐（内核那边是穷尽解构：消息记录里加字段时那边先编译不过）
    let (sender, kind, content) = message.parts();
    let sender = sender_view(sender);
    let blocks = content.iter().map(block_view).collect::<Vec<_>>();
    match kind {
        // 块式入口：正文与附件图片、思考与工具调用原样带走
        wem_agent::agent::message::MessageKind::User => MessageView::user_blocks(sender, blocks),
        wem_agent::agent::message::MessageKind::Assistant => {
            MessageView::assistant_blocks(sender, blocks)
        }
        wem_agent::agent::message::MessageKind::ToolResult => {
            MessageView::tool_results(sender, blocks)
        }
        // 文本类：这几档只装正文（消息记录一侧的构造纪律已核），正文拼回一段。环境与
        // hook 的发送者在接口对象里是固定的一份，照它自己的入口定
        wem_agent::agent::message::MessageKind::Environment => {
            MessageView::environment(text_of(&blocks))
        }
        wem_agent::agent::message::MessageKind::Compact => {
            MessageView::compact(sender, text_of(&blocks))
        }
        wem_agent::agent::message::MessageKind::Notice => {
            MessageView::notice(sender, text_of(&blocks))
        }
        // 业务自己的种类：查表出线，线上仍是产品的那几档；不认识的落 notice 并留痕
        wem_agent::agent::message::MessageKind::Custom(label) => match business_kind_view(label) {
            MessageKind::SubAgent => MessageView::sub_agent(sender, text_of(&blocks)),
            _ => MessageView::notice(sender, text_of(&blocks)),
        },
    }
}

fn sender_view(sender: &wem_agent::agent::message::MessageSender) -> MessageSenderView {
    MessageSenderView::new(sender.as_str())
}

/// 种类级投影：八档一一对应。消息本体按档分支构造（见 message_view），
/// 分类统计与用量事件的分账走这里
pub(crate) fn kind_view(kind: &wem_agent::agent::message::MessageKind) -> MessageKind {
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

/// 业务自己的消息记录标签 → 线上那一档。查表覆盖业务现有的全部标签；不认识的
/// 落 notice（线上没有「未知」档，取最接近的机器消息）并留一条 warn
fn business_kind_view(label: &str) -> MessageKind {
    match label {
        message_label::SUB_AGENT_REPORT => MessageKind::SubAgent,
        other => {
            tracing::warn!(kind = other, "未知的业务消息种类，出线按 notice 投影");
            MessageKind::Notice
        }
    }
}

/// 块级投影：五种块一一对应。工具结果里的子块与 artifact 引用递归翻。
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
            artifact: artifact.as_ref().map(artifact_view),
            task_id: task_id.clone(),
        },
        wem_agent_core::model::vocabulary::ContentBlock::Image { path } => {
            ContentBlockView::Image { path: path.clone() }
        }
    }
}

fn artifact_view(
    artifact: &wem_agent_core::model::vocabulary::ToolArtifactRef,
) -> ToolArtifactRefView {
    let wem_agent_core::model::vocabulary::ToolArtifactRef {
        path,
        original_bytes,
    } = artifact;
    ToolArtifactRefView {
        path: path.clone(),
        original_bytes: *original_bytes,
    }
}

/// 文本类消息的正文：这几档只装正文块（消息记录一侧的构造纪律已核），多个正文块拼成
/// 一段。真碰上非正文块（老消息记录里的坏行）就留痕跳过——不为一行坏数据丢掉整条
/// 消息，也不静默把内容吞掉
fn text_of(blocks: &[ContentBlockView]) -> String {
    let mut text = String::new();
    for block in blocks {
        match block {
            ContentBlockView::Text { text: part } => text.push_str(part),
            other => tracing::warn!(block = ?other, "文本类消息里出现非正文块，已跳过"),
        }
    }
    text
}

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

// ─── 成员快照与会话快照 ─────────────────────────────────────────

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
        // 续传只在订阅那一刻才知道：由订阅侧填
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

// ─── 名册、元数据与挂起交互 ─────────────────────────────────────

/// 登记条目 → 线上行：字段一一对应，自检发现逐条翻档位。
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
        status: roster_status_view(*status),
        model: model.clone(),
        thinking: thinking_level_view(thinking.level),
        thinking_source: thinking_source_view(thinking),
        thinking_levels: thinking_levels
            .iter()
            .map(|level| thinking_level_view(*level))
            .collect(),
        running_tasks: *running_tasks,
        started_at: started_at.clone(),
        finished_at: finished_at.clone(),
        exit_code: *exit_code,
        readiness: readiness.iter().map(readiness_finding_view).collect(),
    }
}

/// 自检发现 → 线上那条：档位翻过去，话原样带走
fn readiness_finding_view(finding: &wem_agent::agent::assembly::Finding) -> ReadinessFindingView {
    ReadinessFindingView {
        level: readiness_level_view(finding.level),
        message: finding.message.clone(),
    }
}

/// 自检档位：域枚举 → 线上枚举（一一对应）
fn readiness_level_view(level: wem_agent::agent::assembly::Level) -> ReadinessLevelView {
    use wem_agent::agent::assembly::Level as Domain;
    match level {
        Domain::Error => ReadinessLevelView::Error,
        Domain::Warning => ReadinessLevelView::Warning,
    }
}

/// 执行单元状态：域枚举 → 线上枚举（一一对应）
fn roster_status_view(status: wem_agent::agent::sessions::session::RosterStatus) -> RosterStatus {
    use wem_agent::agent::sessions::session::RosterStatus as Domain;
    match status {
        Domain::Idle => RosterStatus::Idle,
        Domain::Running => RosterStatus::Running,
        Domain::WaitingForUser => RosterStatus::WaitingForUser,
        Domain::Cancelling => RosterStatus::Cancelling,
        Domain::Hibernated => RosterStatus::Hibernated,
        Domain::Done => RosterStatus::Done,
        Domain::Failed => RosterStatus::Failed,
        Domain::Cancelled => RosterStatus::Cancelled,
        Domain::TimedOut => RosterStatus::TimedOut,
    }
}

/// 名册 → 线上名册：主 agent、子 agent、后台任务三组行各自逐行翻。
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

/// 会话元数据 → 线上通知：名册翻过去，队列原样带走。
pub(crate) fn session_metadata_view(metadata: &SessionMetadata) -> SessionMetadataNotification {
    let SessionMetadata {
        session_id,
        roster,
        queued_inputs,
    } = metadata;
    SessionMetadataNotification {
        session_id: session_id.clone(),
        roster: roster_view(roster),
        queued_inputs: queued_inputs.iter().map(queued_input_view).collect(),
    }
}

/// 挂起审批 → 线上快照：事实的六个字段一一对应。回执通道不在事实里，
/// 快照也不带它——协议层不该有往内核送决定的路子。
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

/// 挂起提问 → 线上快照：每问逐档翻，自动解决窗口原样带走。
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

/// 内核提问 → 线上提问：七个字段一一对应。事件流与挂起快照共用这一份。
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

// ─── 上下文 ─────────────────────────────────────────────────────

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
        // 分账只出线在 Usage 事件里：ContextSnapshot 的 tokens 是按项的占用
        by_kind: _,
        tools_over_budget,
        last_usage,
        recent_usage,
    } = usage;
    // 线上形状把 system 与工具声明也排成条目（界面按条目渲染）；它们在内核里是
    // 字段，恒在且固定在最前两位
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
        // 线上是「按项占用 + 总量 + 预算」一组：内核那边就是这一次的用量快照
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

/// 后台压缩状态 → 线上三档：一一对应。
pub(crate) fn compact_view(status: wem_agent_core::agent::runtime::CompactStatus) -> CompactStatus {
    match status {
        wem_agent_core::agent::runtime::CompactStatus::Idle => CompactStatus::Idle,
        wem_agent_core::agent::runtime::CompactStatus::Running => CompactStatus::Running,
        wem_agent_core::agent::runtime::CompactStatus::Pending => CompactStatus::Pending,
    }
}

/// 一次用量样本 → 线上样本：十一个字段一一对应。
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

/// 工具声明 → 线上条目（界面按它渲染「工具」那一行）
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

// ─── 统计、会话列表与任务输出 ───────────────────────────────────

/// 统计快照 → 线上快照：工具累计在线上是三元组（名, 调用数, 失败数）。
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

/// 会话摘要 → 线上摘要：五个字段一一对应。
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

/// 任务输出读取 → 线上形状。内核用 None 说「这次没读到内容」（首拉时来源
/// 还是空的），线上用 has_output 带同一件事：界面据此保持空态，不追加占位
pub(crate) fn task_output_view(output: Option<&str>) -> TaskOutputResultView {
    TaskOutputResultView {
        output: output.unwrap_or_default().to_string(),
        has_output: output.is_some(),
    }
}

// ─── 身份、配置与运行事实 ───────────────────────────────────────

/// 角色两档一一对应
pub(crate) fn agent_kind_view(kind: wem_agent::agent::AgentKind) -> AgentKind {
    match kind {
        wem_agent::agent::AgentKind::Main => AgentKind::Main,
        wem_agent::agent::AgentKind::Sub => AgentKind::Sub,
    }
}

/// 运行状态五档一一对应
pub(crate) fn run_state_view(state: wem_agent::agent::runtime::AgentRunState) -> AgentRunStateView {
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

/// 一个 agent 的配置 → 线上配置：模型与会话级思考档位都是配置里的写法（None = 跟随
/// 下层）。生效的那一档、来源与能选的档在名册行（roster_entry_view）
pub(crate) fn agent_config_view(config: &wem_agent::agent::config::AgentConfig) -> AgentConfigView {
    let wem_agent::agent::config::AgentConfig {
        model,
        thinking,
        enabled_sources,
        ..
    } = config;
    AgentConfigView {
        model: model.clone(),
        thinking: thinking.map(thinking_level_view),
        enabled_sources: enabled_sources.clone(),
    }
}

/// 思考档位四档一一对应
pub(crate) fn thinking_level_view(
    level: wem_agent_core::model::ThinkingLevel,
) -> ThinkingLevelView {
    use wem_agent_core::model::ThinkingLevel as Domain;
    match level {
        Domain::Off => ThinkingLevelView::Off,
        Domain::Low => ThinkingLevelView::Low,
        Domain::Medium => ThinkingLevelView::Medium,
        Domain::High => ThinkingLevelView::High,
    }
}

/// 生效档位 → 线上的来源五档：被夹过的一律出 clamped（不分哪一层——全局默认被模型
/// 适配也照实标），没夹过按选中的那一层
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

/// 用量观测 → 线上快照：只出六个数。分账与采样历史在 ContextSnapshot 与
/// Usage 事件里各有一份归属，快照不带它们
pub(crate) fn usage_view(
    samples: &wem_agent_core::agent::runtime::UsageSamples,
) -> AgentUsageSnapshotView {
    AgentUsageSnapshotView {
        // 没有样本就是 null：不拿 0 冒充一次测量（界面据此不显示数字）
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

// ─── 权限 ───────────────────────────────────────────────────────

/// 权限快照：免打扰开关 + 规则列表，逐条翻
pub(crate) fn permission_snapshot_view(
    snapshot: &wem_agent::agent::permission::PermissionSnapshot,
) -> PermissionSnapshotView {
    let wem_agent::agent::permission::PermissionSnapshot { bypass, rules } = snapshot;
    PermissionSnapshotView {
        bypass: *bypass,
        rules: rules.iter().map(permission_rule_view).collect(),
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

/// 决策原因逐档一一对应
pub(crate) fn decision_reason_view(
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

/// 规则变更两档一一对应
pub(crate) fn rule_update_view(
    update: &wem_agent::agent::permission::RuleUpdate,
) -> RuleUpdateView {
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

// ─── 工作目录内容、回退点与文件夹 ───────────────────────────────

/// 语音后端状态 → 线上形状：生效后端逐档翻，本地就绪原样带走
pub(crate) fn audio_status_view(status: &wem_agent::audio::AudioStatus) -> AudioStatus {
    AudioStatus {
        active: status.active.as_ref().map(|active| ActiveBackendView {
            id: active.id.clone(),
            wire: match active.wire {
                wem_agent::audio::AudioBackend::Openai => {
                    wem_protocol::settings::AudioBackend::Openai
                }
                wem_agent::audio::AudioBackend::Local => {
                    wem_protocol::settings::AudioBackend::Local
                }
            },
        }),
        is_local_ready: status.is_local_ready,
        local_model: status.local_model.clone(),
    }
}

/// fs.list 的一项：名字、路径、种类、大小、修改时间一一对应
pub(crate) fn directory_entry_view(
    entry: &wem_agent::agent::sessions::DirectoryEntry,
) -> DirectoryEntryView {
    let wem_agent::agent::sessions::DirectoryEntry {
        name,
        path,
        is_directory,
        size_bytes,
        modified_at,
    } = entry;
    DirectoryEntryView {
        name: name.clone(),
        path: path.clone(),
        is_directory: *is_directory,
        size_bytes: *size_bytes,
        modified_at: modified_at.clone(),
    }
}

/// fs.list 的返回：条目逐条投影，「后面还有」原样带过去
pub(crate) fn directory_listing_view(
    listing: &wem_agent::agent::sessions::DirectoryListing,
) -> DirectoryListingView {
    DirectoryListingView {
        entries: listing.entries.iter().map(directory_entry_view).collect(),
        has_more: listing.has_more,
    }
}

/// fs.read 的返回：编码由「是不是二进制」翻成线上那一档，不做转码
pub(crate) fn file_content_view(
    file: &wem_agent::agent::sessions::FileReadResult,
) -> FileContentView {
    let wem_agent::agent::sessions::FileReadResult {
        path,
        version,
        size_bytes,
        is_binary,
        content,
        truncated,
        returned_bytes,
    } = file;
    FileContentView {
        path: path.clone(),
        version: version.clone(),
        size_bytes: *size_bytes,
        is_binary: *is_binary,
        encoding: if *is_binary { "binary" } else { "utf-8" }.to_string(),
        content: content.clone(),
        truncated: *truncated,
        returned_bytes: *returned_bytes,
    }
}

/// fs.write 的返回：成功与冲突都投影成线上形状（业务分支不走错误码）
pub(crate) fn file_write_outcome_view(
    outcome: &wem_agent::agent::sessions::FileWriteOutcome,
) -> FileWriteOutcome {
    let wem_agent::agent::sessions::FileWriteOutcome { version, conflict } = outcome;
    FileWriteOutcome {
        version: version.clone(),
        conflict: conflict.as_ref().map(|conflict| {
            let wem_agent::agent::sessions::FileWriteConflict {
                current_version,
                content,
            } = conflict;
            FileWriteConflictView {
                current_version: current_version.clone(),
                content: content.clone(),
            }
        }),
    }
}

/// 回退点：六个字段一一对应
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

// ─── 知识库：文档与块树 ─────────────────────────────────────────
//
// 知识库交回的都是它自己那一份（工作空间和用例返回的是自有值），这里直接收下，
// 不用为整棵树复制一遍。

/// 一篇文档的块树 → 线上的树，连子块一层层搬。
pub(crate) fn doc_tree_view(tree: wem_knowledge::tree::DocTree) -> DocTreeView {
    let wem_knowledge::tree::DocTree {
        id,
        title,
        props,
        children,
    } = tree;
    DocTreeView {
        id,
        // 根的类型是文件格式里的常数，不是树里的数据
        block_type: wem_knowledge::tree::DocTree::KIND.to_string(),
        title,
        props,
        children: children.into_iter().map(block_node_view).collect(),
    }
}

/// 一个块 → 线上的块：五个字段一一对应，子块跟着走
pub(crate) fn block_node_view(node: wem_knowledge::tree::BlockNode) -> BlockNodeView {
    let wem_knowledge::tree::BlockNode {
        id,
        block_type,
        content,
        reference,
        props,
        children,
    } = node;
    BlockNodeView {
        id,
        block_type,
        content,
        reference,
        props,
        children: children.into_iter().map(block_node_view).collect(),
    }
}

/// 打开或改完一篇文档的结果 → 线上的快照：树和版本号
pub(crate) fn document_snapshot_view(
    snapshot: wem_knowledge::workspace::DocumentSnapshot,
) -> DocumentSnapshot {
    let wem_knowledge::workspace::DocumentSnapshot { document, version } = snapshot;
    DocumentSnapshot {
        document: doc_tree_view(document),
        version,
    }
}

/// 索引里的一行 → 文档清单里的一篇。文件夹是路径去掉文件名那一段；条目哈希、时间、
/// 大小是索引自己记账用的，线上不带。
pub(crate) fn document_summary_view(doc: wem_knowledge::index::DocEntry) -> DocumentSummary {
    let wem_knowledge::index::DocEntry {
        doc_id,
        path,
        title,
        entry_hash: _,
        mtime_ms: _,
        size: _,
    } = doc;
    // 索引里记的就是包在工作空间里的相对路径：客户端不再需要自己还原文件名
    let folder = path.rsplit_once('/').map(|(folder, _)| folder);
    DocumentSummary {
        doc_id,
        title,
        folder: folder.unwrap_or_default().to_string(),
        path,
    }
}

/// 一条检索命中 → 线上的命中：三个字段一一对应
pub(crate) fn search_hit_view(hit: wem_knowledge::index::SearchHit) -> SearchHitView {
    let wem_knowledge::index::SearchHit {
        block_id,
        doc_id,
        body,
    } = hit;
    SearchHitView {
        block_id,
        doc_id,
        body,
    }
}

/// 取块的一项 → 线上的一项：找不到的块是 None，线上就是 null
pub(crate) fn block_lookup_view(entry: wem_knowledge::workspace::BlockLookup) -> BlockLookupView {
    let wem_knowledge::workspace::BlockLookup {
        block_id,
        doc_id,
        doc_title,
        block,
    } = entry;
    BlockLookupView {
        block_id,
        doc_id,
        doc_title,
        block: block.map(block_node_view),
    }
}

/// 放进资源的结果 → 线上的形状：这一版的快照和资源 ID
pub(crate) fn assets_put_result_view(
    put: wem_knowledge::workspace::AssetsPutResult,
) -> AssetsPutResult {
    let wem_knowledge::workspace::AssetsPutResult { snapshot, asset_id } = put;
    AssetsPutResult {
        snapshot: document_snapshot_view(snapshot),
        asset_id,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wem_agent::agent::message::{AgentMessage, MessageSender};
    use wem_agent_core::model::vocabulary::{ContentBlock, ToolArtifactRef};

    /// 五种块、八种种类各自翻成线上形状：断言的是整条 JSON（字段名与结构），
    /// 哪天真把线上字段改了，这条先红
    #[test]
    fn message_view_carries_every_block_and_kind_to_the_wire() {
        let cases = vec![
            (
                AgentMessage::user_blocks(
                    MessageSender::agent("main"),
                    vec![
                        ContentBlock::Text {
                            text: "看图".into(),
                        },
                        ContentBlock::Image {
                            path: "uploads/a.png".into(),
                        },
                    ],
                ),
                json!({
                    "sender": "agent:main",
                    "kind": "user",
                    "content": [
                        { "type": "text", "text": "看图" },
                        { "type": "image", "path": "uploads/a.png" },
                    ],
                }),
            ),
            (
                AgentMessage::assistant_blocks(
                    MessageSender::new(MessageSender::ASSISTANT),
                    vec![
                        ContentBlock::Thinking {
                            text: "先读文件".into(),
                            signature: Some("sig".into()),
                        },
                        ContentBlock::Text {
                            text: "读一下".into(),
                        },
                        ContentBlock::ToolUse {
                            id: "call-1".into(),
                            name: "read_file".into(),
                            input: json!({ "path": "a.rs" }),
                        },
                    ],
                ),
                json!({
                    "sender": "assistant",
                    "kind": "assistant",
                    "content": [
                        { "type": "thinking", "text": "先读文件", "signature": "sig" },
                        { "type": "text", "text": "读一下" },
                        {
                            "type": "tool_use",
                            "id": "call-1",
                            "name": "read_file",
                            "input": { "path": "a.rs" },
                        },
                    ],
                }),
            ),
            (
                AgentMessage::tool_results(
                    MessageSender::tool("shell"),
                    vec![ContentBlock::ToolResult {
                        tool_use_id: "call-1".into(),
                        content: vec![ContentBlock::Text { text: "ok".into() }],
                        is_error: false,
                        artifact: Some(ToolArtifactRef {
                            path: "out.log".into(),
                            original_bytes: 9,
                        }),
                        task_id: Some("task-9".into()),
                    }],
                ),
                json!({
                    "sender": "tool:shell",
                    "kind": "tool_result",
                    "content": [{
                        "type": "tool_result",
                        "tool_use_id": "call-1",
                        "content": [{ "type": "text", "text": "ok" }],
                        "is_error": false,
                        "artifact": { "path": "out.log", "original_bytes": 9 },
                        "task_id": "task-9",
                    }],
                }),
            ),
            (
                AgentMessage::environment("cwd 变了"),
                json!({
                    "sender": "environment",
                    "kind": "environment",
                    "content": [{ "type": "text", "text": "cwd 变了" }],
                }),
            ),
            (
                AgentMessage::compact(MessageSender::new(MessageSender::SYSTEM), "摘要"),
                json!({
                    "sender": "system",
                    "kind": "compact",
                    "content": [{ "type": "text", "text": "摘要" }],
                }),
            ),
            (
                AgentMessage::custom(
                    MessageSender::agent("sub-1"),
                    wem_agent::agent::message_label::SUB_AGENT_REPORT,
                    "干完了",
                ),
                json!({
                    "sender": "agent:sub-1",
                    "kind": "sub_agent",
                    "content": [{ "type": "text", "text": "干完了" }],
                }),
            ),
            (
                AgentMessage::notice(MessageSender::source("shell"), "命令结束"),
                json!({
                    "sender": "source:shell",
                    "kind": "notice",
                    "content": [{ "type": "text", "text": "命令结束" }],
                }),
            ),
        ];

        for (message, expected) in cases {
            let mut value = serde_json::to_value(super::message_view(&message)).expect("可序列化");
            // 时间戳是出线那一刻的钟：先确认它确实出线（字段名固定），值不比
            let created_at = value
                .as_object_mut()
                .expect("线上消息是个对象")
                .remove("created_at_ms")
                .expect("线上消息必须带时间戳");
            assert!(
                created_at.as_i64().is_some_and(|ms| ms > 0),
                "时间戳应为毫秒整数: {created_at}"
            );
            assert_eq!(value, expected, "投影结果与线上形状不一致: {message:?}");
        }
    }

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

    /// 名册行的自检发现原样出线：档位一一对应、话不变；没有发现就是空表
    #[test]
    fn a_roster_row_carries_its_readiness_findings_to_the_wire() {
        use wem_agent::agent::assembly::{Finding, Level};
        use wem_agent::agent::config::{EffectiveThinking, ThinkingLayer};
        use wem_agent::agent::sessions::session::{RosterEntry, RosterStatus as DomainStatus};
        use wem_agent_core::model::ThinkingLevel;

        let entry = |readiness, thinking, thinking_levels| RosterEntry {
            id: "main".to_string(),
            agent_id: Some("main".to_string()),
            name: String::new(),
            summary: String::new(),
            status: DomainStatus::Idle,
            model: "glm-5.3".to_string(),
            thinking,
            thinking_levels,
            running_tasks: 0,
            started_at: None,
            finished_at: None,
            exit_code: None,
            readiness,
        };
        let findings = vec![
            Finding {
                level: Level::Error,
                message: "工作目录 /x 不存在".to_string(),
            },
            Finding {
                level: Level::Warning,
                message: "工具来源 mcp:github 没连上".to_string(),
            },
        ];
        let supported = vec![
            ThinkingLevel::Off,
            ThinkingLevel::Medium,
            ThinkingLevel::High,
        ];

        let value = serde_json::to_value(super::roster_entry_view(&entry(
            findings,
            EffectiveThinking {
                requested: ThinkingLevel::Medium,
                level: ThinkingLevel::Medium,
                layer: ThinkingLayer::Global,
            },
            supported.clone(),
        )))
        .expect("可序列化");
        let clamped = serde_json::to_value(super::roster_entry_view(&entry(
            Vec::new(),
            EffectiveThinking {
                requested: ThinkingLevel::High,
                level: ThinkingLevel::Medium,
                layer: ThinkingLayer::Session,
            },
            supported,
        )))
        .expect("可序列化");
        assert_eq!(
            value,
            json!({
                "id": "main",
                "agent_id": "main",
                "name": "",
                "summary": "",
                "status": "idle",
                "model": "glm-5.3",
                "thinking": "medium",
                "thinking_source": "global",
                "thinking_levels": ["off", "medium", "high"],
                "running_tasks": 0,
                "started_at": null,
                "finished_at": null,
                "exit_code": null,
                "readiness": [
                    { "level": "error", "message": "工作目录 /x 不存在" },
                    { "level": "warning", "message": "工具来源 mcp:github 没连上" },
                ],
            })
        );
        assert!(
            clamped["thinking_source"] == json!("clamped")
                && clamped["thinking"] == json!("medium")
                && clamped["thinking_levels"] == json!(["off", "medium", "high"])
                && clamped["readiness"].as_array().is_some_and(Vec::is_empty),
            "被夹的档照实出线、没有发现就是空表：{clamped}"
        );
    }
}
