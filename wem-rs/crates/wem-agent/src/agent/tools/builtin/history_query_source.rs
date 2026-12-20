//! 历史检索——history_search 工具查的那条线。
//!
//! 接口对象与它唯一的消费者住在一起：HistoryQuerySource 的实现是会话装配层的
//! SessionHistoryQuery（落到 AgentMessageLog），注册时把 Arc 交进工具，不经
//! ToolContext 转手——工具自己持有它查的是什么。记录与命中的形状用 storage 的
//! MessageRecord / MessageSearchHit：日志的读模型只有一份，工具不另造

use crate::agent::storage::MessageSearchHit;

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
    fn search(&self, query: HistoryQuery) -> Result<Vec<MessageSearchHit>, String>;
}

/// 没有历史可查的来源：独立装配（没有数据库）用它，检索恒为空
pub(crate) struct NoHistory;

impl HistoryQuerySource for NoHistory {
    fn search(&self, _query: HistoryQuery) -> Result<Vec<MessageSearchHit>, String> {
        Ok(Vec::new())
    }
}
