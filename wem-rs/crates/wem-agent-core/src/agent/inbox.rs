//! 收件箱 — 投递给 agent 的输入：谁发的、什么时候生效、排队时是什么样。
//!
//! 队列本身与投递点（step 边界）在 runtime/agent.rs；这里只有「来源」与「档位」
//! 这两个所有投递方都要说的词，以及排队区的读模型 QueuedInput。出线的那一份在
//! wem-protocol 的 wire/agent/run，由 daemon 投影。
//!
//! 来源的种类词汇归业务：有哪几档、标签怎么拼、线上什么形状都由业务定。内核只
//! 认两件机制上要的事——排在队列哪一档（priority）与日志里怎么称呼（kind）。

use std::fmt::Debug;

use serde::Serialize;

/// 入站消息的来源。实现留在业务：内核只按它排队、按它记日志，并把它的身份
/// 原样搬进出线事件（含义是业务的事）
pub trait InboundSource: Send + Sync + Debug {
    /// 队列内排序权重：越小越先被消费
    fn priority(&self) -> u8;
    /// 种类名（业务词汇）：日志与出线投影按它认，内核不解释
    fn kind(&self) -> &str;
    /// 业务身份（任务 id、另一个 agent 的 id 这类）：内核只搬运，不认识它
    fn id(&self) -> Option<&str> {
        None
    }
    /// 显示名（可缺）：内核只搬运，不认识它
    fn display_name(&self) -> Option<&str> {
        None
    }
}

/// 投递档位：这条输入最早什么时候能进窗口
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryTiming {
    /// 并入当前轮：下一个 step 边界
    NextStep,
    /// 等本轮结束：模型不再要工具时；队列非空就续跑
    #[default]
    NextTurn,
}

#[derive(Debug, Clone)]
pub struct QueuedInput {
    pub id: String,
    pub text: String,
    pub timing: DeliveryTiming,
}
