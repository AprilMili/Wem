//! 会话库的领域侧：行到领域的折叠、事务的编排。
//!
//! SQL 在 wem-db（存储契约的 SQLite 实现），这里不认识 SQLite：拿到的行是 JSON
//! 正文，折成 AgentMessage、历史页、会话摘要都在这里；agents 行 config 列那段 JSON
//!（AgentRecord）的编码也留在 agent 侧——表的形状由 wem-db 的行类型表达，内容怎么
//! 编码归这里。
//!
//! 文档的块数据不在数据库里，在 wem-knowledge 的 wemd 包里。

pub mod agent_repo;
pub mod background_repo;
mod repo_init;
pub mod session_repo;

pub use repo_init::{Db, init_db, init_memory_db};
