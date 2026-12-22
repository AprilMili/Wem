//! 日志读取：消息行与历史操作行的反序列化与查询

use wem_db::{HistoryActionRow, MessageRow, RepoError, SessionStore};

use crate::agent::message::AgentMessage;
use crate::agent::storage::history::{HistoryAction, HistoryActionEntry};

/// 一条从日志里读出来的消息及其存储位置。
#[derive(Clone)]
pub struct LoadedMessage {
    pub seq: i64,
    /// 写入时刻（ISO 8601）：回退点的标签用
    pub created_at: String,
    /// 写入时刻（UTC Unix 毫秒）：时间范围筛选与检索回报用
    pub created_at_ms: i64,
    pub message: AgentMessage,
}

// ─── 日志读取 ────────────────────────────────────────────────────

/// 读全部消息（按 seq 升序；坏行容错跳过）
pub fn load_messages(
    store: &dyn SessionStore,
    agent_id: &str,
) -> Result<Vec<LoadedMessage>, RepoError> {
    load_messages_after(store, agent_id, -1)
}

/// 读 after_seq 之后的消息（按 seq 升序；坏行容错跳过）。只有模型视图的
/// 折叠从下界起读（见 fold_start）；界面历史、检索、回退点与压缩边界的换算照旧
/// 读全量——它们要的正是全部原始行
pub fn load_messages_after(
    store: &dyn SessionStore,
    agent_id: &str,
    after_seq: i64,
) -> Result<Vec<LoadedMessage>, RepoError> {
    Ok(parse_messages(store.messages_after(agent_id, after_seq)?))
}

/// 最近 limit 条带工具块的消息（assistant 的 tool_use、tool_result 的结果），新的在前。
/// 事件补发按调用 id 回消息记录取正文时用：能被补发的调用都在事件环里，只读环够得着
/// 的这一段，更早的历史不必整份读进来
pub fn load_recent_tool_calls(
    store: &dyn SessionStore,
    agent_id: &str,
    limit: usize,
) -> Result<Vec<LoadedMessage>, RepoError> {
    Ok(parse_messages(store.recent_tool_calls(agent_id, limit)?))
}

/// 一行 → 一条消息。损坏行要告警：静默跳过会留下孤儿 tool_use（协议 400）且无从排查
fn parse_messages(rows: Vec<MessageRow>) -> Vec<LoadedMessage> {
    rows.into_iter()
        .filter_map(|row| match serde_json::from_str::<AgentMessage>(&row.payload) {
            Ok(message) => Some(LoadedMessage {
                seq: row.seq,
                created_at: row.created_at,
                created_at_ms: row.created_at_ms,
                message,
            }),
            Err(e) => {
                tracing::warn!(seq = row.seq, error = %e, "session Message 反序列化失败，已跳过（旧数据或损坏行）");
                None
            }
        })
        .collect()
}

pub fn load_actions(
    store: &dyn SessionStore,
    agent_id: &str,
) -> Result<Vec<HistoryActionEntry>, RepoError> {
    Ok(store
        .history_actions(agent_id)?
        .into_iter()
        .filter_map(
            |HistoryActionRow {
                 seq,
                 at_seq,
                 payload,
             }| match serde_json::from_str::<HistoryAction>(&payload) {
                Ok(action) => Some(HistoryActionEntry {
                    seq,
                    at_seq,
                    action,
                }),
                Err(error) => {
                    tracing::warn!(seq, %error, "历史操作反序列化失败，已跳过");
                    None
                }
            },
        )
        .collect())
}

// ─── 序号与存在性 ────────────────────────────────────────────────

/// 消息历史是否存在——索引行缺失但消息在的孤儿会话恢复用。
/// 读失败返回 Err：调用方据此拒绝装载或拒绝销毁，不把「读不出来」当成「没有」。
pub fn has_messages(store: &dyn SessionStore, agent_id: &str) -> Result<bool, RepoError> {
    store.has_messages(agent_id)
}

/// 最大的消息序号（rewind 边界校验用）。没有消息是 None 而非 0——seq 0 就是
/// 第一条消息，冒充 0 分不开「还没有事件」和「有一条事件」。读失败返回 Err。
pub fn max_seq(store: &dyn SessionStore, agent_id: &str) -> Result<Option<i64>, RepoError> {
    store.max_message_seq(agent_id)
}
