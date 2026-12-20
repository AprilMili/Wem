//! 循环的记录出口：循环只交事实，不碰存储。
//!
//! 「进记录是业务管的」——什么时候写、写什么形状、写到哪，内核一个字不碰。
//! 循环在固定的点把发生的事实原样交出去，业务落完记录把「要进上下文的消息」
//! 交回来，内核只负责 append。
//!
//! 实现约束（不变量）：先落盘、后返回。返回 Ok 即承诺「事实已持久」，内核
//! 随后才把消息写进内存上下文；落盘失败返回 Err 时，内核不进窗口也不发
//! 「已消费」类事件——崩溃不丢事实，窗口与记录永远一致。
//!
//! `enqueued` 是同步 fn、其余是 async fn，不是漏写：入队账必须在幂等锁内
//! 落盘（判定与落账原子），锁里不能 await；其余事实都在锁外交出。
//!
//! 记录侧的折叠词汇（HistoryAction）在业务的 agent::history，跟这件事是一家。

use crate::agent::inbox::QueuedInput;
use crate::agent::message::AgentMessage;
use crate::agent::runtime::PendingMessage;
use crate::agent::runtime::RunEnded;
use crate::agent::tools::ToolResult;

/// 记录出口的失败。只有「写不进记录」一类，按写的是哪本账分两个变体；
/// 业务实现把底层错误（DB 故障、序列化失败）的原话带在里层。
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RecorderError {
    /// 消息记录写失败（HistoryWrite 一路）：事实没落盘，内核据此不进窗口
    #[error("消息记录写入失败: {0}")]
    History(String),
    /// 排队账写失败（入队 / 销账一路）：账与队列不一致会让重启重投双份
    #[error("排队账写入失败: {0}")]
    Input(String),
}

/// 一次模型输出的记录事实：助手消息的内容形状。块的拼装顺序就是模型输出
/// 顺序（思考 → 正文 → 工具调用），回传时各协议按此投影。
#[derive(Debug, Clone)]
pub struct ModelOutputFact {
    pub thinking: String,
    /// 思考签名（Anthropic 系；落盘后原样回传）
    pub thinking_signature: Option<String>,
    pub text_response: String,
    /// 工具调用按模型给出的顺序
    pub tool_calls: Vec<ToolUseFact>,
}

/// 一条工具调用的声明事实（assistant 消息里的 tool_use 块）。
#[derive(Debug, Clone)]
pub struct ToolUseFact {
    pub id: String,
    pub name: String,
    /// 原始 JSON 参数（业务侧按协议组装成输入块）
    pub args_json: String,
}

/// 一条工具结果的记录事实：调用 id + 这次调用的产出（core 的 `ToolResult`：
/// 正文 / 图片路径 / 出错标记 / 产物引用）。真实执行结果与取消补发的占位
/// 结果同形——业务不需要知道那条结果是「没跑完」的。
#[derive(Debug, Clone)]
pub struct ToolResultFact {
    pub call_id: String,
    pub outcome: ToolResult,
}

/// 循环的记录出口。实现要求：所有方法先落盘、后返回（见模块注释的不变量）。
#[async_trait::async_trait]
pub trait RunRecorder: Send + Sync {
    /// 一条输入进入等待队列（幂等锁内的原子写；崩溃恢复按它重投）
    fn enqueued(&self, id: &str, input: &QueuedInput) -> Result<(), RecorderError>;

    /// 模型输出事实。返回进上下文的那条消息（含思考 / 正文 / 工具调用块）
    async fn model_output(&self, output: &ModelOutputFact) -> Result<AgentMessage, RecorderError>;

    /// 断流保全：流被中断时已生成的半截输出（签名没拿到，按无签名落）。
    /// 返回进上下文的那条消息
    async fn interrupted_output(
        &self,
        text: String,
        thinking: String,
    ) -> Result<AgentMessage, RecorderError>;

    /// 工具结果事实。返回进上下文的那条消息（同一步的结果合成一条，与
    /// assistant 的 tool_use 一一对应相邻）
    async fn tool_results(&self, results: &[ToolResultFact])
    -> Result<AgentMessage, RecorderError>;

    /// 取走的排队输入事实：业务在此销账（写 Claim）并落记录。
    /// 返回进上下文的消息（入队时已构造完整，投递直接写窗口）
    async fn claimed_inputs(
        &self,
        inputs: &[PendingMessage],
    ) -> Result<Vec<AgentMessage>, RecorderError>;

    /// 核心生成的通知（预算到线、催收报告、hook 拒绝理由、畸形调用提醒）。
    /// 措辞归 PromptText（内核构造），业务只落记录——落盘成功后内核 append
    /// 自己构造的那条，对象不必绕一圈交回
    async fn notice(&self, message: AgentMessage) -> Result<(), RecorderError>;

    /// 一轮终态事实。终态不进上下文，无消息返回
    async fn run_ended(&self, run: RunEnded) -> Result<(), RecorderError>;
}
