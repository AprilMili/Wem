//! 模型可见文案的出口——循环自己的话：催促、拒绝理由、占位、后台交代。
//!
//! 文案是可配置 harness 的一部分，不是内核里的字符串——措辞住在业务侧
//!（wem-agent 的 DefaultPrompt），内核只管在正确的时机调正确的方法。
//! 不给默认实现：一给默认值，那段文案就变成事实上的产品文案，又漏回内核。
//! 装配上下文时说的话（身份段、规则、环境块、摘要）在业务的
//! AssemblyPrompt，与这里的 9 句分属两侧。

pub trait PromptText: Send + Sync {
    /// 子 agent 想结束但没交报告时的催促
    fn nudge_stalled(&self) -> String;
    /// 一批工具调用结构坏掉、整批丢弃时给模型的说明（errors = 各条错误）
    fn tool_calls_incomplete(&self, errors: &str) -> String;
    /// 取消导致没执行的调用补的结果
    fn cancelled_tool_result(&self) -> String;
    /// stop hook 拒绝收尾时注入的理由
    fn stop_hook_block(&self, reason: &str) -> String;
    /// 单次 Run 的 token 预算用完之后给模型的收尾说明（cap = 预算上限）。
    /// 措辞里怎么指路（改哪个配置项、还是换会话）是产品的事
    fn budget_exceeded(&self, cap: u64) -> String;
    /// 后台任务的进度报告（elapsed = 已运行时长的可读写法）
    fn background_progress(&self, elapsed: &str, tail: &str) -> String;
    /// 后台任务长时间没动静的提醒
    fn background_silent(&self, elapsed: &str, tail: &str) -> String;
    /// 作业超过时限被框架停下时的完成通知（带任务摘要）
    fn background_timed_out(&self, summary: &str) -> String;
    /// 本轮可用工具有增减时给模型的通知（added / removed = 新增与移除的工具名）：
    /// 模型不会凭记忆去调已经没了的工具
    fn tools_changed(&self, added: &[String], removed: &[String]) -> String;
}
