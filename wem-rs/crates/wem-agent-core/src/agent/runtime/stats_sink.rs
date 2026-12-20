//! 运行统计的记账口：循环在固定的点交出事实，累计与展示归业务。
//!
//! 内核只定义「在哪几个点记什么」（AgentLoop 调用）；累计器、快照与
//! /stats 的读模型都在业务侧（wem-agent 的 agent::stats）。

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
