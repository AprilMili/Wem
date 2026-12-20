//! 运行统计的记账口：循环在固定的点交出事实，累计与展示归业务。
//!
//! 内核只定义「在哪几个点记什么」（AgentLoop 调用）；产品的累计器、快照与
//! /stats 的读模型在业务侧（wem-agent 的 agent::stats）。内核自带一份最小的
//! 内存累计，给没有产品的调用方当默认值

use std::sync::atomic::{AtomicU64, Ordering};

/// 循环的记账口。实现要求：原子操作 + 短临界区，记账不能阻塞循环。
pub trait StatsSink: Send + Sync {
    fn record_step(&self);
    fn record_tokens(&self, in_tokens: u64, out_tokens: u64);
    /// 一批工具调用的结果：(工具名, 是否出错)
    fn record_tools(&self, tools: &[(&str, bool)]);
    fn record_completed(&self);
    fn record_error(&self);
    fn record_cancelled(&self);
}

// ─── 内存累计 ──────────────────────────────────────────────────

/// 内存里的累计器：几个原子计数，读侧按需取。独立使用的默认记账口
#[derive(Debug, Default)]
pub struct MemoryStats {
    steps: AtomicU64,
    input_tokens: AtomicU64,
    output_tokens: AtomicU64,
    tool_calls: AtomicU64,
    tool_errors: AtomicU64,
    completed: AtomicU64,
    errors: AtomicU64,
    cancelled: AtomicU64,
}

impl MemoryStats {
    /// 记过账的 Step 数
    pub fn steps(&self) -> u64 {
        self.steps.load(Ordering::Relaxed)
    }

    /// (输入 token, 输出 token)
    pub fn tokens(&self) -> (u64, u64) {
        (
            self.input_tokens.load(Ordering::Relaxed),
            self.output_tokens.load(Ordering::Relaxed),
        )
    }

    /// (工具调用数, 其中出错的)
    pub fn tools(&self) -> (u64, u64) {
        (
            self.tool_calls.load(Ordering::Relaxed),
            self.tool_errors.load(Ordering::Relaxed),
        )
    }

    /// (完成的 Run, 出错的, 取消的)
    pub fn runs(&self) -> (u64, u64, u64) {
        (
            self.completed.load(Ordering::Relaxed),
            self.errors.load(Ordering::Relaxed),
            self.cancelled.load(Ordering::Relaxed),
        )
    }
}

impl StatsSink for MemoryStats {
    fn record_step(&self) {
        self.steps.fetch_add(1, Ordering::Relaxed);
    }

    fn record_tokens(&self, in_tokens: u64, out_tokens: u64) {
        self.input_tokens.fetch_add(in_tokens, Ordering::Relaxed);
        self.output_tokens.fetch_add(out_tokens, Ordering::Relaxed);
    }

    fn record_tools(&self, tools: &[(&str, bool)]) {
        for (_, is_error) in tools {
            self.tool_calls.fetch_add(1, Ordering::Relaxed);
            if *is_error {
                self.tool_errors.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn record_completed(&self) {
        self.completed.fetch_add(1, Ordering::Relaxed);
    }

    fn record_error(&self) {
        self.errors.fetch_add(1, Ordering::Relaxed);
    }

    fn record_cancelled(&self) {
        self.cancelled.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 六个记账口各记各的账，读回来一笔不少
    #[test]
    fn every_recorded_fact_is_counted_under_its_own_counter() {
        let stats = MemoryStats::default();
        stats.record_step();
        stats.record_step();
        stats.record_tokens(10, 5);
        stats.record_tokens(7, 2);
        stats.record_tools(&[("read_file", false), ("shell_exec", true)]);
        stats.record_completed();
        stats.record_error();
        stats.record_cancelled();

        assert_eq!(stats.steps(), 2);
        assert_eq!(stats.tokens(), (17, 7));
        assert_eq!(stats.tools(), (2, 1));
        assert_eq!(stats.runs(), (1, 1, 1));
    }
}
