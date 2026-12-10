//! 会话域的对外数据形状 — 错误类型 + 响应摘要
//!
//! 这些类型没有行为归属，是本域对外接口的返回形状：api 层和 daemon
//! 消费它们。有行为归属的类型各跟其概念同文件（Session 在 session.rs、
//! AgentMessageLog 在 agent_message_log.rs），这里只收接口形状。

use serde::Serialize;

// ─── 启动一轮对话的错误 ────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum StartChatError {
    #[error("Session not found")]
    SessionNotFound,
    #[error("Session is already running")]
    SessionBusy,
    #[error("Duplicate request")]
    DuplicateRequestId,
    #[error("Event log write failed: {0}")]
    EventLog(String),
}

#[derive(Debug, thiserror::Error)]
pub enum ResolvePermissionError {
    #[error("Session not found")]
    SessionNotFound,
    #[error("No pending approval")]
    NoPendingApproval,
    #[error("Approval channel closed")]
    ApprovalChannelClosed,
}

/// 回答提问（session.resolve_question）的失败
#[derive(Debug, thiserror::Error)]
pub enum ResolveQuestionError {
    #[error("Session not found")]
    SessionNotFound,
    #[error("No pending question")]
    NoPendingQuestion,
    #[error("Question channel closed")]
    QuestionChannelClosed,
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateContextError {
    #[error("Session not found")]
    SessionNotFound,
    #[error("Session is closing")]
    SessionClosing,
}

/// 读模型查询（会话快照 / agent 快照 / agent 历史）的失败：对象不存在，
/// 或底层存储读取失败——RPC 层据此区分 NOT_FOUND 与 INTERNAL，
/// 不把存储故障伪装成「不存在」
#[derive(Debug, thiserror::Error)]
pub enum SnapshotError {
    #[error("{0} 不存在")]
    NotFound(String),
    #[error("读取失败: {0}")]
    Storage(String),
}

// ─── reload 结果摘要（RPC 应答 + config_info 更新的数据源）─────

#[derive(Debug, Clone, Serialize)]
pub struct ReloadSummary {
    pub default_model: String,
    pub default_provider: String,
    pub provider_count: usize,
    pub max_tokens: u32,
}

// ─── 工作目录内容（session.list_files）────────────────────────

/// 目录里的一项。形状对齐桌面端的 fs:readdir：@ 文件候选直接复用同一个调用面，
/// 所以一项里带名字和绝对路径，还带「是文件还是目录」——客户端要能分开排序、
/// 分开列。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    pub name: String,
    /// 绝对路径（客户端把它当 @ 候选的取值带回）
    pub path: String,
    pub is_directory: bool,
    pub is_file: bool,
}

// ─── 文件系统只读视图（fs.list / fs.read / fs.stat）────────────────

/// 目录里的一项（fs.list）：比 @ 候选多带大小与修改时间，文件树右侧要显示它们。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryEntry {
    pub name: String,
    /// 绝对路径：客户端后续的 fs.read / fs.stat 直接把它回传
    pub path: String,
    pub is_directory: bool,
    /// 文件大小（字节）；目录为 None
    pub size_bytes: Option<u64>,
    /// 修改时间（RFC3339）；读不到就是 None
    pub modified_at: Option<String>,
}

/// 一层目录的一条页 + 后面还有没有。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectoryListing {
    pub entries: Vec<DirectoryEntry>,
    /// 这一页之后还有条目（客户端凭它决定要不要继续拉）
    pub has_more: bool,
}

/// 一个文件的内容视图。二进制只给标记，不给正文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileView {
    pub path: String,
    /// 文件总大小（截断与否都报真实的那个数）
    pub size_bytes: u64,
    pub is_binary: bool,
    pub content: String,
    pub truncated: bool,
    pub returned_bytes: u64,
}

/// 一个路径的元信息。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileStat {
    pub path: String,
    pub is_file: bool,
    pub is_directory: bool,
    /// 文件大小；目录为 0
    pub size_bytes: u64,
    pub modified_at: Option<String>,
}

/// 只读视图的失败。分开「不存在」与「不许看」：前者客户端刷新列表，
/// 后者它要说清是被权限门拒了（换个路径没用，得改规则）
#[derive(Debug, thiserror::Error)]
pub enum FileViewError {
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Denied(String),
    #[error("{0}")]
    BadRequest(String),
}
