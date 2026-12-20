//! 消息记录的写命令与读侧折叠（历史动作）：存储这一侧的词汇。
//!
//! 一条消息的原子形状在 agent::message（内核形状转出），Run 的终态事实在
//! agent::runtime::run_ended。「往记录里写什么」（HistoryWrite、InputCommand、
//! PersistFn、InputPersistFn）与「读侧怎么把辅助索引折回消息列表」
//!（HistoryAction）是业务的事，定义在这里——内核只有记录出口
//!（runtime::recorder：交事实，不碰存储）。

use wem_agent_core::agent::message::AgentMessage;
use wem_agent_core::agent::runtime::RecorderBoundary;
use wem_agent_core::agent::runtime::RunEnded;

use serde::{Deserialize, Serialize};
use std::sync::Arc;

use wem_agent_core::agent::inbox::DeliveryTiming;

/// 写入历史时使用的命令；AgentMessage 与其余变体落在不同的存储。
#[derive(Debug, Clone)]
pub enum HistoryWrite {
    Message(AgentMessage),
    Compact {
        /// 必须是 Compact 消息（AgentMessage::compact 构造）：重放靠种类认出
        /// 压缩边界，写入侧不改它的种类
        summary: AgentMessage,
        /// 被取代的前导消息条数（从当前消息列表头部算起）；0 = 只写了压缩消息。
        /// 消息记录据此换算成边界 seq，尾部内容不复制
        replaced_messages: usize,
    },
    Clear,
    Rewind {
        target_seq: i64,
        snapshot_point: Option<String>,
        reason: String,
        notice: AgentMessage,
    },
    RunEnded {
        run: RunEnded,
    },
}

/// 待处理输入的非历史写入指令。历史侧的写入都走 HistoryWrite；只有尚未进入
/// 对话的输入需要单独的入队与销账。崩溃恢复不做「重新入队」：没消费的输入
/// 由 claim_pending_queued_inputs 原样转成正式消息并销账（转正与删账同一事务）
#[derive(Debug, Clone)]
pub enum InputCommand {
    Enqueue {
        id: String,
        delivery: DeliveryTiming,
        message: AgentMessage,
    },
    Claim {
        ids: Vec<String>,
    },
}

/// 历史写入回调（装配时注入）。落盘键（主 = 会话 id、子 = agent_id）在构造
/// 闭包时固化，不随调用传递——调用方不知道自己写哪条流，也不该知道。
pub type PersistFn = Arc<dyn Fn(HistoryWrite) -> Result<(), String> + Send + Sync>;

pub type InputPersistFn = Arc<dyn Fn(InputCommand) -> Result<(), String> + Send + Sync>;

// ─── 内核边界 → 写命令 ────────────────────────────────────────

/// 上下文管理器交来的边界翻成数据库写命令。回退经记录出口时没有文件快照点，
/// 通知就是原因本身；带快照点的回退仍由会话直接写 HistoryWrite::Rewind
impl From<RecorderBoundary> for HistoryWrite {
    fn from(boundary: RecorderBoundary) -> Self {
        match boundary {
            RecorderBoundary::Compact {
                summary,
                replaced_messages,
            } => HistoryWrite::Compact {
                summary,
                replaced_messages,
            },
            RecorderBoundary::Clear => HistoryWrite::Clear,
            RecorderBoundary::Rewind { target_seq, reason } => HistoryWrite::Rewind {
                target_seq: target_seq as i64,
                snapshot_point: None,
                notice: AgentMessage::user(reason.clone()),
                reason,
            },
        }
    }
}

/// 消息记录上消息之外的第二类事实（读侧折叠的词汇）。
/// serde 形状是持久形状的一部分：改任何字段或标签，老行就读丢。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HistoryAction {
    Compact {
        summary_seq: i64,
        /// 压缩取代到哪一条为止（seq）：上下文 = 压缩消息 + seq 更大的原始消息
        replaced_through_seq: i64,
    },
    Clear,
    Rewind {
        target_seq: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot_point: Option<String>,
        reason: String,
    },
    RunEnded {
        run: RunEnded,
    },
}

impl HistoryAction {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Compact { .. } => "compact",
            Self::Clear => "clear",
            Self::Rewind { .. } => "rewind",
            Self::RunEnded { .. } => "run_ended",
        }
    }
}
