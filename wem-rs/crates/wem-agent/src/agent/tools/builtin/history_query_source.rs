//! 历史检索——`history_search` 工具查的那条线。
//!
//! 接口对象与它唯一的消费者住在一起（第 14 条）：`HistoryQuerySource` 的实现
//! 是会话装配层的 `SessionHistoryQuery`（落到 `AgentMessageLog`），注册时把
//! `Arc` 交进工具，不经 ToolContext 转手——工具自己持有它查的是什么。

use wem_agent_core::agent::message::AgentMessage;

/// 历史里的一条记录（消息 + 它在物理日志里的位置与落库时刻）。
#[derive(Debug, Clone)]
pub(crate) struct HistoryRecord {
    pub seq: i64,
    /// 落库时刻（UTC Unix 毫秒）：检索结果按时间标注
    pub created_at_ms: i64,
    pub message: AgentMessage,
}

/// 一条命中及其相邻上下文。上下文按追加顺序取邻域，不参与查询匹配。
#[derive(Debug, Clone)]
pub(crate) struct HistorySearchHit {
    pub hit: HistoryRecord,
    pub before: Vec<HistoryRecord>,
    pub after: Vec<HistoryRecord>,
}

/// 一次追加历史的检索。scope_id 圈定会话，agent_id 圈定其中哪个 agent；
/// limit 是命中上限，context 是命中前后各带多少条邻域。
#[derive(Debug, Clone)]
pub(crate) struct HistoryQuery {
    pub scope_id: String,
    pub agent_id: String,
    pub query: String,
    pub limit: usize,
    pub context: usize,
}

/// 历史查询边界。工具只提供 agent id 与查询参数，不接触上层对象或数据库。
pub(crate) trait HistoryQuerySource: Send + Sync {
    fn search(&self, query: HistoryQuery) -> Result<Vec<HistorySearchHit>, String>;
}
