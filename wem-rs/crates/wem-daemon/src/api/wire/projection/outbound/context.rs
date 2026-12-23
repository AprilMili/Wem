//! 上下文的投影：agent.context 返回的报告快照（占用、分段、压缩历史、警告、用量采样），
//! 外加按条目渲染要用的组合产物。
//!
//! 条目里排在最前的 system 与工具声明在内核里是字段，这里补成条目：界面按条目渲染。
//! ContextChanged 事件带的小数字（占用的分类、预算、压缩状态）也从这里投影。

use wem_agent::agent::context::ContextView;

use wem_agent_core::agent::runtime::{
    CompactionHistory, CompactionReason, ContextReport, Segment, SystemSource, UsedTokens,
};
use wem_protocol::wire::agent::context::{
    CompactStatus, CompactionHistoryView, CompactionReasonView, ContextEntryStatsView,
    ContextEntryView, ContextRuntimeView, ContextSegmentView, ContextSnapshot,
    ContextToolDefinitionView, ContextToolSetView, ContextUsageSampleView, ContextUsedView,
    SystemSourceView,
};

use super::message::{artifact_view, kind_view, message_view};

/// 上下文快照：内核的报告 + 这一请求的会话与成员 id。报告的字段一一对应出线；
/// facts（有效消息上的标签）的出线形状随后加
pub(crate) fn context_view(
    view: &ContextView,
    session_id: &str,
    agent_id: &str,
) -> ContextSnapshot {
    let ContextView {
        model,
        generation,
        context,
        stats,
        report,
    } = view;
    let ContextReport {
        step,
        budget_tokens,
        used,
        compact,
        recent_usage,
        segments,
        history,
        warnings,
        // 标签线随后给出线形状；这一步不出线
        facts: _,
    } = report;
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
        step: *step,
        generation: *generation,
        entries,
        stats: ContextEntryStatsView {
            environment_count: stats.environment_count,
            message_count: stats.message_count,
            message_by_kind: stats
                .by_kind
                .iter()
                .map(|(kind, count)| (kind_view(kind), *count))
                .collect(),
        },
        used: used_view(used),
        budget_tokens: *budget_tokens,
        compact: compact_view(*compact),
        recent_usage: recent_usage.iter().map(usage_sample_view).collect(),
        segments: segments.iter().map(segment_view).collect(),
        history: compaction_history_view(history),
        warnings: warnings.clone(),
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

/// 占用的分类 → 线上形状：六个数一一对应（ContextChanged 事件与 agent.context 快照共用）
pub(crate) fn used_view(used: &UsedTokens) -> ContextUsedView {
    let UsedTokens {
        total,
        system,
        environment,
        tools,
        summary,
        messages,
    } = *used;
    ContextUsedView {
        total,
        system,
        environment,
        tools,
        summary,
        messages,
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

/// 报告里的一段 → 线上分段：五档一一对应，字段逐个构造（不带 ..）
fn segment_view(segment: &Segment) -> ContextSegmentView {
    match segment {
        Segment::System { source, tokens } => ContextSegmentView::System {
            source: system_source_view(*source),
            tokens: *tokens,
        },
        Segment::Tools {
            sources,
            count,
            tokens,
            deferred_sources,
            over_budget,
        } => ContextSegmentView::Tools {
            sources: sources.clone(),
            count: *count,
            tokens: *tokens,
            deferred_sources: deferred_sources.clone(),
            over_budget: *over_budget,
        },
        Segment::Environment { initial, tokens } => ContextSegmentView::Environment {
            initial: *initial,
            tokens: *tokens,
        },
        Segment::Summary {
            tokens,
            covered_messages,
        } => ContextSegmentView::Summary {
            tokens: *tokens,
            covered_messages: *covered_messages,
        },
        Segment::Messages {
            start,
            count,
            tokens,
            artifacts,
        } => ContextSegmentView::Messages {
            start: *start,
            count: *count,
            tokens: *tokens,
            artifacts: artifacts
                .iter()
                .map(|(artifact, tokens)| (artifact_view(artifact), *tokens))
                .collect(),
        },
    }
}

fn system_source_view(source: SystemSource) -> SystemSourceView {
    match source {
        SystemSource::Default => SystemSourceView::Default,
        SystemSource::Override => SystemSourceView::Override,
    }
}

fn compaction_history_view(history: &CompactionHistory) -> CompactionHistoryView {
    let CompactionHistory {
        folded_messages,
        summaries,
        last,
    } = *history;
    CompactionHistoryView {
        folded_messages,
        summaries,
        last: last.map(compaction_reason_view),
    }
}

fn compaction_reason_view(reason: CompactionReason) -> CompactionReasonView {
    match reason {
        CompactionReason::OverLine => CompactionReasonView::OverLine,
        CompactionReason::Overflow => CompactionReasonView::Overflow,
        CompactionReason::Manual => CompactionReasonView::Manual,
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
