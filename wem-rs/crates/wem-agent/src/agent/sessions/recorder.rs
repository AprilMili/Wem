//! 会话的记录实现：内核交来事实，这里落消息记录并把「要进上下文的消息」交回。
//!
//! 落盘键（主 = 会话 id、子 = agent_id）与快照关点的身份在装配时固化——这份
//! 只知道自己的身份，不认识会话对象。所有方法先落盘、后返回：
//! 返回 Ok 即承诺「事实已持久」，内核随后才把消息写进内存上下文。

use crate::agent::history::{HistoryWrite, InputCommand, InputPersistFn, PersistFn};
use crate::agent::message::MessageSender;
use crate::agent::tools::shared::edit_snapshot::EditSnapshotStore;
use std::sync::Arc;
use wem_agent_core::agent::inbox::QueuedInput;
use wem_agent_core::agent::message::AgentMessage;
use wem_agent_core::agent::runtime::PendingMessage;
use wem_agent_core::agent::runtime::RecorderError;
use wem_agent_core::agent::runtime::RunEnded;
use wem_agent_core::agent::runtime::recorder::{ModelOutputFact, RunRecorder, ToolResultFact};
use wem_agent_core::model::vocabulary::ContentBlock;

pub(crate) struct SessionRecorder {
    persist: PersistFn,
    input_persist: InputPersistFn,
    /// 编辑快照出口：一轮收尾时关掉该 agent 的当前点，下一轮重新开
    edit_snapshots: Arc<dyn EditSnapshotStore>,
    scope_id: String,
    agent_id: String,
}

impl SessionRecorder {
    pub(crate) fn new(
        persist: PersistFn,
        input_persist: InputPersistFn,
        edit_snapshots: Arc<dyn EditSnapshotStore>,
        scope_id: String,
        agent_id: String,
    ) -> Self {
        Self {
            persist,
            input_persist,
            edit_snapshots,
            scope_id,
            agent_id,
        }
    }

    /// 消息记录一路的失败都归 History
    fn write(&self, write: HistoryWrite) -> Result<(), RecorderError> {
        (self.persist)(write).map_err(RecorderError::History)
    }

    /// 同一步的全部 tool_result 合并进一条 user 消息（与 assistant 的 tool_use
    /// 一一对应相邻）；事实里的产出（文字 + 图片路径 + 出错标记）在此组装成
    /// 协议层块列表（Text + Image 子块）
    fn tool_result_blocks(facts: &[ToolResultFact]) -> Vec<ContentBlock> {
        facts
            .iter()
            .map(|fact| {
                let mut blocks = vec![ContentBlock::Text {
                    text: fact.outcome.content.clone(),
                }];
                blocks.extend(
                    fact.outcome
                        .images
                        .iter()
                        .map(|p| ContentBlock::Image { path: p.clone() }),
                );
                ContentBlock::ToolResult {
                    tool_use_id: fact.call_id.clone(),
                    content: blocks,
                    is_error: fact.outcome.is_error(),
                    artifact: fact.outcome.artifact.clone(),
                    // 附加事实由结果自带，这里只搬运
                    metadata: fact.outcome.metadata.clone(),
                    task_id: fact.outcome.task_id.clone(),
                }
            })
            .collect()
    }

    /// 助手消息的内容块，拼装顺序即模型输出顺序（思考 → 正文 → 工具调用），
    /// 回传时各协议按此投影（Chat→reasoning_content 字段、Responses→reasoning item）
    fn assistant_blocks(fact: &ModelOutputFact) -> Vec<ContentBlock> {
        let mut blocks = Vec::new();
        if !fact.thinking.is_empty() {
            blocks.push(ContentBlock::Thinking {
                text: fact.thinking.clone(),
                signature: fact.thinking_signature.clone(),
            });
        }
        if !fact.text_response.is_empty() {
            blocks.push(ContentBlock::Text {
                text: fact.text_response.clone(),
            });
        }
        for tc in &fact.tool_calls {
            blocks.push(ContentBlock::ToolUse {
                id: tc.id.clone(),
                name: tc.name.clone(),
                input: wem_agent_core::agent::tools::model_input(&tc.args_json),
            });
        }
        blocks
    }
}

#[async_trait::async_trait]
impl RunRecorder for SessionRecorder {
    fn enqueued(&self, id: &str, input: &QueuedInput) -> Result<(), RecorderError> {
        (self.input_persist)(InputCommand::Enqueue {
            id: id.to_string(),
            delivery: input.timing,
            message: input.message.clone(),
        })
        .map_err(RecorderError::Input)
    }

    async fn model_output(&self, output: &ModelOutputFact) -> Result<AgentMessage, RecorderError> {
        let message = AgentMessage::assistant_blocks(
            MessageSender::new(MessageSender::ASSISTANT),
            Self::assistant_blocks(output),
        );
        self.write(HistoryWrite::Message(message.clone()))?;
        Ok(message)
    }

    async fn interrupted_output(
        &self,
        text: String,
        thinking: String,
    ) -> Result<AgentMessage, RecorderError> {
        let mut blocks = Vec::new();
        if !thinking.is_empty() {
            blocks.push(ContentBlock::Thinking {
                text: thinking,
                signature: None,
            });
        }
        if !text.is_empty() {
            blocks.push(ContentBlock::Text { text });
        }
        let message =
            AgentMessage::assistant_blocks(MessageSender::new(MessageSender::ASSISTANT), blocks);
        self.write(HistoryWrite::Message(message.clone()))?;
        Ok(message)
    }

    async fn tool_results(
        &self,
        results: &[ToolResultFact],
    ) -> Result<AgentMessage, RecorderError> {
        let message = AgentMessage::tool_results(
            MessageSender::new(MessageSender::TOOL),
            Self::tool_result_blocks(results),
        );
        self.write(HistoryWrite::Message(message.clone()))?;
        Ok(message)
    }

    async fn claimed_inputs(
        &self,
        inputs: &[PendingMessage],
    ) -> Result<Vec<AgentMessage>, RecorderError> {
        for input in inputs {
            // 先落记录、后销账：中途崩溃时未销的重投、已销的不重投。
            // 两条路各归各的变体（History / Input），排障时知道坏的是哪本账
            self.write(HistoryWrite::Message(input.input.message.clone()))?;
            (self.input_persist)(InputCommand::Claim {
                ids: vec![input.id.clone()],
            })
            .map_err(RecorderError::Input)?;
        }
        Ok(inputs
            .iter()
            .map(|input| input.input.message.clone())
            .collect())
    }

    async fn notice(&self, message: AgentMessage) -> Result<(), RecorderError> {
        self.write(HistoryWrite::Message(message))
    }

    async fn run_ended(&self, run: RunEnded) -> Result<(), RecorderError> {
        self.write(HistoryWrite::RunEnded { run })?;
        // 一轮收尾：关掉本轮的编辑快照点，下一轮的首次编辑重新开
        self.edit_snapshots
            .close_point(&self.scope_id, &self.agent_id);
        Ok(())
    }
}
