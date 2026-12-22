//! 统计的投影：agent.stats 的返回。
//!
//! 工具累计在线上是三元组（名, 调用数, 失败数）。

use wem_protocol::wire::agent::stats::StatsSnapshot;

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
