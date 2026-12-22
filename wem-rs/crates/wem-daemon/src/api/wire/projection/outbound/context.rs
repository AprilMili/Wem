//! 上下文的投影：一次上下文快照（条目、按项占用、预算、后台压缩状态、用量样本）。
//!
//! 条目里排在最前的 system 与工具声明在内核里是字段，这里补成条目：界面按条目渲染。

use wem_agent::agent::context::ContextView;

use wem_protocol::wire::agent::context::{
    CompactStatus, ContextEntryStatsView, ContextEntryView, ContextRuntimeView, ContextSnapshot,
    ContextTokenUsageView, ContextToolDefinitionView, ContextToolSetView, ContextUsageSampleView,
};

use super::message::{kind_view, message_view};

/// 上下文快照：内核的观测 + 这一请求的会话与成员 id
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
