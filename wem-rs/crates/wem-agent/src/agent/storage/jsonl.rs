//! 独立使用的 JSONL 记录器：一行一条追加写，消息与边界进同一个文件。
//!
//! 守内核的约束——先落盘、后返回：每行写完刷到磁盘才返回。内存记录器在内核
//!（runtime::recorder::InMemoryRecorder），这里只有落盘的那一种

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use wem_agent_core::agent::inbox::PendingMessage;
use wem_agent_core::agent::inbox::QueuedInput;
use wem_agent_core::agent::message::AgentMessage;
use wem_agent_core::agent::runtime::recorder::{ModelOutputFact, RunRecorder, ToolResultFact};
use wem_agent_core::agent::runtime::{RecorderBoundary, RecorderError, RunEnded};

use crate::agent::storage::history::HistoryWrite;

// ─── 文件格式 ──────────────────────────────────────────────────

/// JSONL 一行的形状：与 HistoryWrite 的变体一一对应。是文件格式的一部分——
/// 改任何标签或字段，旧文件就读丢
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HistoryLine {
    Message(AgentMessage),
    Compact {
        summary: AgentMessage,
        /// 被取代的前导消息条数（从当前消息列表头部算起），与 HistoryWrite 同义
        replaced_messages: usize,
    },
    Clear,
    /// 回退：只保留最前面的 target_seq 条消息。本文件里序号按消息条数从 1 起；
    /// 产品数据库里的 seq 另有算法，两边不互通
    Rewind {
        target_seq: usize,
        reason: String,
    },
    RunEnded {
        run: RunEnded,
    },
}

// ─── JSONL 记录器 ──────────────────────────────────────────────

/// JSONL 记录器：一行一条，追加写；每行写完刷到磁盘才返回。
/// 每行一次 fsync 是「返回 Ok 即已持久」这个承诺的代价
pub struct JsonlRecorder {
    path: PathBuf,
    file: Mutex<File>,
}

impl JsonlRecorder {
    /// 打开（不存在就创建）一个追加写的记录文件
    pub fn open(path: &Path) -> Result<Self, String> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|error| format!("打开记录文件失败 {}: {error}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            file: Mutex::new(file),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn write_line(&self, line: &HistoryLine) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(line).map_err(|error| error.to_string())?;
        bytes.push(b'\n');
        let mut file = self.file.lock().unwrap_or_else(|e| e.into_inner());
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.flush().map_err(|error| error.to_string())?;
        file.sync_data().map_err(|error| error.to_string())
    }

    fn write_history(&self, write: HistoryWrite) -> Result<(), String> {
        let line = match write {
            HistoryWrite::Message(message) => HistoryLine::Message(message),
            HistoryWrite::Compact {
                summary,
                replaced_messages,
            } => HistoryLine::Compact {
                summary,
                replaced_messages,
            },
            HistoryWrite::Clear => HistoryLine::Clear,
            HistoryWrite::Rewind {
                target_seq, reason, ..
            } => HistoryLine::Rewind {
                target_seq: usize::try_from(target_seq).map_err(|_| "回退目标不能是负数")?,
                reason,
            },
            HistoryWrite::RunEnded { run } => HistoryLine::RunEnded { run },
        };
        self.write_line(&line)
    }
}

#[async_trait]
impl RunRecorder for JsonlRecorder {
    /// 入队账不落文件：文件只记对话事实，排队中的输入在被取走时才成为消息
    fn enqueued(&self, _id: &str, _input: &QueuedInput) -> Result<(), RecorderError> {
        Ok(())
    }

    async fn model_output(&self, output: &ModelOutputFact) -> Result<AgentMessage, RecorderError> {
        let message = output.to_message();
        self.write_history(HistoryWrite::Message(message.clone()))
            .map_err(RecorderError::History)?;
        Ok(message)
    }

    async fn interrupted_output(
        &self,
        text: String,
        thinking: String,
    ) -> Result<AgentMessage, RecorderError> {
        let message = ModelOutputFact::interrupted(text, thinking).to_message();
        self.write_history(HistoryWrite::Message(message.clone()))
            .map_err(RecorderError::History)?;
        Ok(message)
    }

    async fn tool_results(
        &self,
        results: &[ToolResultFact],
    ) -> Result<AgentMessage, RecorderError> {
        let message = ToolResultFact::to_message(results);
        self.write_history(HistoryWrite::Message(message.clone()))
            .map_err(RecorderError::History)?;
        Ok(message)
    }

    async fn claimed_inputs(
        &self,
        inputs: &[PendingMessage],
    ) -> Result<Vec<AgentMessage>, RecorderError> {
        for input in inputs {
            self.write_history(HistoryWrite::Message(input.input.message.clone()))
                .map_err(RecorderError::History)?;
        }
        Ok(inputs
            .iter()
            .map(|input| input.input.message.clone())
            .collect())
    }

    async fn notice(&self, message: AgentMessage) -> Result<(), RecorderError> {
        self.write_history(HistoryWrite::Message(message))
            .map_err(RecorderError::History)
    }

    async fn run_ended(&self, run: RunEnded) -> Result<(), RecorderError> {
        self.write_history(HistoryWrite::RunEnded { run })
            .map_err(RecorderError::History)
    }

    /// 上下文管理器的边界与循环事实写进同一个文件：load_initial_context 读回时
    /// 才认得出压缩从哪条起算
    async fn boundary(&self, boundary: RecorderBoundary) -> Result<(), RecorderError> {
        self.write_history(boundary.into())
            .map_err(RecorderError::History)
    }
}

/// 读回有效消息：按写入顺序重放，压缩边界、清空与回退按 HistoryWrite 的语义折进去
pub fn load_initial_context(path: &Path) -> Result<Vec<AgentMessage>, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|error| format!("读记录文件失败 {}: {error}", path.display()))?;
    let mut messages: Vec<AgentMessage> = Vec::new();
    for (index, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let parsed: HistoryLine = serde_json::from_str(line).map_err(|error| {
            format!("{}:{} 不是合法的记录行: {error}", path.display(), index + 1)
        })?;
        match parsed {
            HistoryLine::Message(message) => messages.push(message),
            HistoryLine::Compact {
                summary,
                replaced_messages,
            } => {
                // 前导消息被摘要取代：摘要接在最前面，尾部原样保留
                let keep_from = replaced_messages.min(messages.len());
                let tail = messages.split_off(keep_from);
                messages.clear();
                messages.push(summary);
                messages.extend(tail);
            }
            HistoryLine::Clear => messages.clear(),
            HistoryLine::Rewind { target_seq, .. } => messages.truncate(target_seq),
            HistoryLine::RunEnded { .. } => {}
        }
    }
    Ok(messages)
}
