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
//! 记录侧的折叠词汇（HistoryAction）在业务的 agent::storage::history，跟这件事是一家。

use std::sync::Mutex;

use crate::agent::inbox::PendingMessage;
use crate::agent::inbox::QueuedInput;
use crate::agent::message::AgentMessage;
use crate::agent::runtime::RunEnded;
use crate::agent::tools::{ToolResult, model_input};
use crate::model::vocabulary::ContentBlock;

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

// ─── 事实 → 消息 ──────────────────────────────────────────────

impl ModelOutputFact {
    /// 一次模型输出落成助手消息：思考 → 正文 → 工具调用，顺序即模型输出顺序
    ///（回传时各协议按此投影：Chat→reasoning_content、Responses→reasoning item）。
    /// 记录器们共用这一份拼法，消息记录里的形状只有一种
    pub fn to_message(&self) -> AgentMessage {
        let mut blocks = Vec::new();
        if !self.thinking.is_empty() {
            blocks.push(ContentBlock::Thinking {
                text: self.thinking.clone(),
                signature: self.thinking_signature.clone(),
            });
        }
        if !self.text_response.is_empty() {
            blocks.push(ContentBlock::Text {
                text: self.text_response.clone(),
            });
        }
        for tool_call in &self.tool_calls {
            blocks.push(ContentBlock::ToolUse {
                id: tool_call.id.clone(),
                name: tool_call.name.clone(),
                input: model_input(&tool_call.args_json),
            });
        }
        AgentMessage::assistant_blocks(blocks)
    }

    /// 断流保全的半截输出：签名没拿到，按无签名落
    pub fn interrupted(text: String, thinking: String) -> Self {
        Self {
            thinking,
            thinking_signature: None,
            text_response: text,
            tool_calls: Vec::new(),
        }
    }
}

impl ToolResultFact {
    /// 同一步的全部 tool_result 合成一条消息（与 assistant 的 tool_use 一一对应相邻）；
    /// 事实里的产出（文字 + 图片路径 + 出错标记 + 标签）在此组装成内容块列表。
    /// 标签跟着结果块走：账扫块里的标签，摘要顶替掉这条消息时事实随之消失
    pub fn to_message(facts: &[Self]) -> AgentMessage {
        let blocks = facts
            .iter()
            .map(|fact| {
                let mut blocks = vec![ContentBlock::Text {
                    text: fact.outcome.content.clone(),
                }];
                blocks.extend(
                    fact.outcome
                        .images
                        .iter()
                        .map(|path| ContentBlock::Image { path: path.clone() }),
                );
                ContentBlock::ToolResult {
                    tool_use_id: fact.call_id.clone(),
                    content: blocks,
                    is_error: fact.outcome.is_error(),
                    artifact: fact.outcome.artifact.clone(),
                    task_id: fact.outcome.task_id.clone(),
                    tags: fact.outcome.tags.clone(),
                }
            })
            .collect();
        AgentMessage::tool_results(blocks)
    }
}

/// 上下文管理的边界事实：压缩、清空、回退改写了有效视图，消息记录得知道
/// 「从哪条起被取代」「截到哪条」。内核只定事实的种类，怎么落盘归记录实现
#[derive(Debug, Clone)]
pub enum RecorderBoundary {
    /// 压缩：前导的 replaced_messages 条被 summary 取代，尾部原样保留
    Compact {
        summary: AgentMessage,
        replaced_messages: usize,
    },
    /// 对话清空：之前的消息不再进入后续上下文
    Clear,
    /// 回退：只保留最前面的 target_seq 条消息
    Rewind { target_seq: usize, reason: String },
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

    /// 上下文管理的边界（压缩 / 清空 / 回退）。与循环事实走同一个出口：
    /// 消息记录只有这一条写路径，上下文管理器不另拿一个落盘闭包
    async fn boundary(&self, boundary: RecorderBoundary) -> Result<(), RecorderError>;
}

// ─── 内存记录器 ────────────────────────────────────────────────

/// 内存记录器：消息、终态与边界留在进程里，供测试与独立使用读回。
/// 「盘」就是内存里的 Vec，返回即可读——同样守住先落盘后返回的约束
#[derive(Debug, Default)]
pub struct InMemoryRecorder {
    messages: Mutex<Vec<AgentMessage>>,
    runs: Mutex<Vec<RunEnded>>,
    boundaries: Mutex<Vec<RecorderBoundary>>,
}

impl InMemoryRecorder {
    /// 按写入顺序的全部消息
    pub fn messages(&self) -> Vec<AgentMessage> {
        self.messages
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// 每轮的终态，按结束顺序
    pub fn run_outcomes(&self) -> Vec<RunEnded> {
        self.runs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// 上下文管理器交来的边界，按发生顺序
    pub fn boundaries(&self) -> Vec<RecorderBoundary> {
        self.boundaries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn push(&self, message: AgentMessage) {
        self.messages
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(message);
    }
}

#[async_trait::async_trait]
impl RunRecorder for InMemoryRecorder {
    /// 入队账在内存里不记：没有重启就没有重投；被取走的输入经 claimed_inputs 落成消息
    fn enqueued(&self, _id: &str, _input: &QueuedInput) -> Result<(), RecorderError> {
        Ok(())
    }

    async fn model_output(&self, output: &ModelOutputFact) -> Result<AgentMessage, RecorderError> {
        let message = output.to_message();
        self.push(message.clone());
        Ok(message)
    }

    async fn interrupted_output(
        &self,
        text: String,
        thinking: String,
    ) -> Result<AgentMessage, RecorderError> {
        let message = ModelOutputFact::interrupted(text, thinking).to_message();
        self.push(message.clone());
        Ok(message)
    }

    async fn tool_results(
        &self,
        results: &[ToolResultFact],
    ) -> Result<AgentMessage, RecorderError> {
        let message = ToolResultFact::to_message(results);
        self.push(message.clone());
        Ok(message)
    }

    async fn claimed_inputs(
        &self,
        inputs: &[PendingMessage],
    ) -> Result<Vec<AgentMessage>, RecorderError> {
        for input in inputs {
            self.push(input.input.message.clone());
        }
        Ok(inputs
            .iter()
            .map(|input| input.input.message.clone())
            .collect())
    }

    async fn notice(&self, message: AgentMessage) -> Result<(), RecorderError> {
        self.push(message);
        Ok(())
    }

    async fn run_ended(&self, run: RunEnded) -> Result<(), RecorderError> {
        self.runs
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(run);
        Ok(())
    }

    async fn boundary(&self, boundary: RecorderBoundary) -> Result<(), RecorderError> {
        self.boundaries
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push(boundary);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::vocabulary::Tag;

    /// 模型输出的三段按输出顺序落成一条助手消息；断流保全的没有签名
    #[test]
    fn model_output_becomes_one_assistant_message_in_output_order() {
        let fact = ModelOutputFact {
            thinking: "想".into(),
            thinking_signature: Some("sig".into()),
            text_response: "答".into(),
            tool_calls: vec![ToolUseFact {
                id: "t1".into(),
                name: "read_file".into(),
                args_json: r#"{"path":"a.rs"}"#.into(),
            }],
        };
        let message = fact.to_message();
        let kinds: Vec<&str> = message
            .content()
            .iter()
            .map(|block| match block {
                ContentBlock::Thinking { .. } => "thinking",
                ContentBlock::Text { .. } => "text",
                ContentBlock::ToolUse { .. } => "tool_use",
                _ => "other",
            })
            .collect();
        assert_eq!(kinds, vec!["thinking", "text", "tool_use"]);

        let interrupted = ModelOutputFact::interrupted("半截".into(), String::new());
        assert_eq!(interrupted.thinking_signature, None, "断流没有签名");
        assert!(interrupted.tool_calls.is_empty(), "断流不会有工具调用");
    }

    /// 每条结果的标签进它自己那个结果块：事实跟着结果走，错误结果的也不落
    #[test]
    fn result_tags_ride_on_their_own_result_blocks() {
        let seen = |key: &str| Tag::new("file.seen", key, serde_json::json!({ "version": "v" }));
        let message = ToolResultFact::to_message(&[
            ToolResultFact {
                call_id: "a".into(),
                outcome: ToolResult::ok("ok").with_tags(vec![seen("a.rs")]),
            },
            ToolResultFact {
                call_id: "b".into(),
                outcome: ToolResult::error("boom").with_tags(vec![seen("b.rs")]),
            },
            ToolResultFact {
                call_id: "c".into(),
                outcome: ToolResult::ok("no tags"),
            },
        ]);
        let tagged: Vec<(&str, Vec<&str>)> = message
            .content()
            .iter()
            .filter_map(|block| match block {
                ContentBlock::ToolResult {
                    tool_use_id, tags, ..
                } => Some((
                    tool_use_id.as_str(),
                    tags.iter().map(|tag| tag.key.as_str()).collect(),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(
            tagged,
            [("a", vec!["a.rs"]), ("b", vec!["b.rs"]), ("c", vec![])]
        );
    }
}
