//! 运行统计：全局跨 session 统计 agent 的关键指标（步数、token、工具调用、
//! 完成/出错/取消）。
//!
//! 总量那几个计数器直接用内核的 MemoryStats（同一组事实不记两份），这里只多一张
//! 按工具名分的表；AgentStats::snapshot 把两者合成一份快照（供 /stats 命令 /
//! daemon HTTP 展示）。出线的 StatsSnapshot 在 wem-protocol，由 daemon 投影。
use std::collections::HashMap;
use std::sync::Mutex;

use wem_agent_core::agent::runtime::{MemoryStats, StatsSink};

/// 单个工具的调用统计（累计器与快照共用这一份，不拆成两组）。
/// 只记失败率的两笔原料：调用数与失败数。不记「结果利用率」（返回了但下一轮
/// 没用上）——那要拿后续轨迹对账，运行期测不出来，不在这里造一个测不准的指标
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ToolStat {
    pub calls: u64,
    pub errors: u64,
}

/// 统计快照（一次性搬出后，供展示 / 序列化）
#[derive(Debug, Clone)]
pub struct StatsSnapshot {
    pub total_steps: u64,
    pub total_tokens_in: u64,
    pub total_tokens_out: u64,
    pub completed: u64,
    pub errors: u64,
    pub cancelled: u64,
    /// (工具名, 该工具的累计)，按调用次数降序
    pub tools: Vec<(String, ToolStat)>,
}

pub struct AgentStats {
    totals: MemoryStats,
    tool_stats: Mutex<HashMap<String, ToolStat>>,
}

impl AgentStats {
    pub fn new() -> Self {
        Self {
            totals: MemoryStats::default(),
            tool_stats: Mutex::new(HashMap::new()),
        }
    }

    pub fn snapshot(&self) -> StatsSnapshot {
        let tool_stats = self.tool_stats.lock().unwrap_or_else(|e| e.into_inner());
        let mut tools: Vec<(String, ToolStat)> = tool_stats
            .iter()
            .map(|(name, stat)| (name.clone(), stat.clone()))
            .collect();
        tools.sort_by_key(|(_, stat)| std::cmp::Reverse(stat.calls));
        let (tokens_in, tokens_out) = self.totals.tokens();
        let (completed, errors, cancelled) = self.totals.runs();
        StatsSnapshot {
            total_steps: self.totals.steps(),
            total_tokens_in: tokens_in,
            total_tokens_out: tokens_out,
            completed,
            errors,
            cancelled,
            tools,
        }
    }
}

impl Default for AgentStats {
    fn default() -> Self {
        Self::new()
    }
}

impl StatsSink for AgentStats {
    fn record_step(&self) {
        self.totals.record_step();
    }

    fn record_tokens(&self, in_tokens: u64, out_tokens: u64) {
        self.totals.record_tokens(in_tokens, out_tokens);
    }

    /// 按工具名分账；总量那一组聚合计数（不分名的调用数 / 错误数）这里用不上，
    /// 所以不记，快照里也没有它们
    fn record_tools(&self, tools: &[(&str, bool)]) {
        let mut map = self.tool_stats.lock().unwrap_or_else(|e| e.into_inner());
        for (name, is_error) in tools {
            let stat = map.entry((*name).to_string()).or_default();
            stat.calls += 1;
            if *is_error {
                stat.errors += 1;
            }
        }
    }

    fn record_completed(&self) {
        self.totals.record_completed();
    }

    fn record_error(&self) {
        self.totals.record_error();
    }

    fn record_cancelled(&self) {
        self.totals.record_cancelled();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_and_snapshots() {
        let s = AgentStats::new();
        s.record_step();
        s.record_step();
        s.record_tokens(100, 50);
        s.record_tokens(200, 80);
        s.record_tools(&[("read_file", false), ("grep", false), ("shell_exec", true)]);
        s.record_completed();
        s.record_error();

        let snap = s.snapshot();
        assert_eq!(snap.total_steps, 2);
        assert_eq!(snap.total_tokens_in, 300);
        assert_eq!(snap.total_tokens_out, 130);
        assert_eq!(snap.completed, 1);
        assert_eq!(snap.errors, 1);
        assert_eq!(snap.tools.len(), 3);
        let read_file = snap.tools.iter().find(|(n, _)| n == "read_file").unwrap();
        assert_eq!(
            read_file.1,
            ToolStat {
                calls: 1,
                errors: 0
            }
        );
        let grep = snap.tools.iter().find(|(n, _)| n == "grep").unwrap();
        assert_eq!(
            grep.1,
            ToolStat {
                calls: 1,
                errors: 0
            }
        );
        let shell = snap.tools.iter().find(|(n, _)| n == "shell_exec").unwrap();
        assert_eq!(
            shell.1,
            ToolStat {
                calls: 1,
                errors: 1
            }
        );
    }

    /// 同一个工具的成功与失败各记一笔，且按工具分账：谁失败记在谁头上
    #[test]
    fn success_and_failure_are_counted_per_tool() {
        let s = AgentStats::new();
        s.record_tools(&[("grep", true), ("grep", false), ("read_file", false)]);
        let snap = s.snapshot();
        let stat = |name: &str| {
            snap.tools
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, stat)| stat.clone())
                .expect("记过账的工具都在快照里")
        };
        assert_eq!(
            stat("grep"),
            ToolStat {
                calls: 2,
                errors: 1
            }
        );
        assert_eq!(
            stat("read_file"),
            ToolStat {
                calls: 1,
                errors: 0
            }
        );
    }

    #[test]
    fn tool_stats_sort_by_calls_desc() {
        let s = AgentStats::new();
        s.record_tools(&[("grep", false), ("grep", false), ("read_file", false)]);
        let snap = s.snapshot();
        assert_eq!(snap.tools[0].0, "grep");
        assert_eq!(snap.tools[0].1.calls, 2);
    }
}
