//! 会话列表：sessions 索引行的读模型

use wem_db::{RepoError, SessionStore};

/// 索引行是否存在（= 会话在列表里有条目）
pub fn exists(store: &dyn SessionStore, session_id: &str) -> Result<bool, RepoError> {
    store.session_exists(session_id)
}

/// 会话归属的权威读点：sessions.folder（空串 = 全局会话）。
///
/// 索引行就是归属本身，装载时不能拿当前配置的 working_dir 重算——改配置里的
/// working_dir 不算改会话归属（那一行是建行时定下的，见
/// Session::derive_folder 与 recovery.rs 的 ensure_session_row）。
///
/// 没有索引行是 Ok(None)：装载路径上那说明建行失败，调用方据此回退到配置
/// 推导，而不是把会话当成全局会话；空串才是全局会话；读失败是 Err。
pub fn session_folder(
    store: &dyn SessionStore,
    session_id: &str,
) -> Result<Option<String>, RepoError> {
    store.session_folder(session_id)
}

/// sessions 表索引行的读模型。出线那份在 wem-protocol，由 daemon 投影。
#[derive(Debug, Clone)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub updated_at: String,
    pub message_count: u64,
    /// 文件夹路径（None = 全局 session）
    pub folder: Option<String>,
}

/// 列出会话摘要（按 updated_at DESC；folder 过滤：None=全部）
pub fn list_session_summaries(
    store: &dyn SessionStore,
    folder: Option<&str>,
) -> Result<Vec<SessionSummary>, RepoError> {
    Ok(store
        .sessions(folder)?
        .into_iter()
        .map(|row| SessionSummary {
            id: row.id,
            folder: (!row.folder.is_empty()).then_some(row.folder),
            title: row.title,
            message_count: row.message_count as u64,
            updated_at: row.updated_at,
        })
        .collect())
}
