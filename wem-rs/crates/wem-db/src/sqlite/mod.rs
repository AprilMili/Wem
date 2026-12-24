//! 契约的 SQLite 实现：SqliteDb 持有连接，实现三张契约面（会话、agent、后台任务），
//! 知识索引的读写是它自己的方法；SqliteTx 是事务里的句柄。
//! SQL 按领域分文件（session / agents / tasks / knowledge），建表在 schema。

mod agents;
mod knowledge;
mod schema;
mod session;
mod tasks;

pub use knowledge::SEARCH_LIMIT;
pub(crate) use schema::{create_session_schema, ensure_knowledge_schema};

use std::sync::{Arc, Mutex};

use rusqlite::{Connection, Transaction};

use crate::RepoError;
use crate::rows::{
    AgentRow, BackgroundTaskRow, HistoryActionRow, InputRow, MessageRow, SessionRow,
};
use crate::store::{
    AgentRemoval, AgentStore, InputWrite, NewAgent, NewMessage, SessionRemoval, SessionStore,
    TaskStore,
};

// 事务闭包里再调 SqliteDb 的方法会自锁（同一把非重入 Mutex，同一个线程）：
// debug 构建在入口直接拦下，release 靠文档约定
#[cfg(debug_assertions)]
thread_local! {
    static TRANSACTION_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(debug_assertions)]
struct TransactionDepth;

#[cfg(debug_assertions)]
impl TransactionDepth {
    fn enter() -> Self {
        TRANSACTION_DEPTH.with(|depth| depth.set(depth.get() + 1));
        Self
    }
}

#[cfg(debug_assertions)]
impl Drop for TransactionDepth {
    fn drop(&mut self) {
        TRANSACTION_DEPTH.with(|depth| depth.set(depth.get() - 1));
    }
}

fn debug_assert_not_in_transaction(what: &str) {
    #[cfg(debug_assertions)]
    if TRANSACTION_DEPTH.with(|depth| depth.get() > 0) {
        panic!(
            "{what} 在 SqliteDb::transaction 闭包内被调用：闭包内只能使用传入的 SqliteTx；\
             Db clone 共享同一把非重入锁，在闭包里再调它会自锁"
        );
    }
    #[cfg(not(debug_assertions))]
    let _ = what;
}

/// 一条连接的持有者。克隆共享同一条连接（Arc 在里面），锁也在里面拿：上层按领域操作
/// 调契约方法，要跨操作原子提交就用 transaction
#[derive(Clone)]
pub struct SqliteDb {
    conn: Arc<Mutex<Connection>>,
}

impl SqliteDb {
    pub(crate) fn new(conn: Connection) -> crate::Db {
        Self {
            conn: Arc::new(Mutex::new(conn)),
        }
    }

    /// 一笔事务：闭包里的句柄同时是三张领域操作面；闭包返回 Err 整笔回滚，
    /// 连接锁一直握到提交或回滚之后——闭包里读到的就是本事务写下的。
    ///
    /// 闭包内只能用传入的 SqliteTx，不能捕获并调用任何 Db（含 clone、本对象的
    /// 其它方法）：它们都要拿同一把非重入的 std Mutex，会当场自锁。debug 构建
    /// 在入口断言拦下这类调用
    pub fn transaction<T>(
        &self,
        f: impl FnOnce(&SqliteTx<'_>) -> Result<T, RepoError>,
    ) -> Result<T, RepoError> {
        debug_assert_not_in_transaction("SqliteDb::transaction");
        let conn = crate::lock(&self.conn);
        let tx = conn.unchecked_transaction()?;
        #[cfg(debug_assertions)]
        let _depth = TransactionDepth::enter();
        let outcome = f(&SqliteTx { tx: &tx });
        match outcome {
            Ok(value) => {
                tx.commit()?;
                Ok(value)
            }
            Err(error) => Err(error),
        }
    }

    /// 测试与迁移直连。业务代码不经这里——它绕过了契约，也绕过了错误翻译
    pub fn with_connection<R>(&self, f: impl FnOnce(&Connection) -> R) -> R {
        debug_assert_not_in_transaction("SqliteDb::with_connection");
        let conn = crate::lock(&self.conn);
        f(&conn)
    }
}

/// 事务里的句柄：只借用调用方那笔事务，绝不自己提交；同时是三张领域操作面
///
/// 自带事务的契约面（SessionRemoval::delete_session_facts、AgentRemoval::release_agent）
/// 不在 SqliteTx 上：它们内部再开一笔事务，放进事务里会撞「transaction within a
/// transaction」。这两个面只由 SqliteDb 实现。
///
/// ```compile_fail
/// use wem_db::{AgentRemoval, SessionRemoval, SqliteTx};
/// fn db_only_faces_are_unavailable(tx: &SqliteTx<'_>) {
///     let _ = tx.release_agent("sub-1", "now");
///     let _ = tx.delete_session_facts("session-1", &[]);
/// }
/// ```
pub struct SqliteTx<'a> {
    tx: &'a Transaction<'a>,
}

/// 两边共有的操作面：连接与事务句柄各实现一次，差别只在连接怎么拿
macro_rules! store_impls {
    ($($trait:ident { $(fn $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty => $func:path;)* })*) => {
        $(
            impl $trait for SqliteDb {
                $(fn $name(&self, $($arg: $ty),*) -> $ret {
                    debug_assert_not_in_transaction(concat!(
                        stringify!($trait),
                        "::",
                        stringify!($name)
                    ));
                    let conn = crate::lock(&self.conn);
                    $func(&conn, $($arg),*)
                })*
            }
            impl<'a> $trait for SqliteTx<'a> {
                $(fn $name(&self, $($arg: $ty),*) -> $ret {
                    $func(&self.tx, $($arg),*)
                })*
            }
        )*
    };
}

/// 自带事务的契约面：只实现给连接；事务句柄上不存在，编译期就调不到
macro_rules! db_only_impls {
    ($($trait:ident { $(fn $name:ident($($arg:ident: $ty:ty),*) -> $ret:ty => $func:path;)* })*) => {
        $(
            impl $trait for SqliteDb {
                $(fn $name(&self, $($arg: $ty),*) -> $ret {
                    debug_assert_not_in_transaction(concat!(
                        stringify!($trait),
                        "::",
                        stringify!($name)
                    ));
                    let conn = crate::lock(&self.conn);
                    $func(&conn, $($arg),*)
                })*
            }
        )*
    };
}

store_impls! {
    SessionStore {
        fn append_message(message: NewMessage<'_>, now: &str) -> Result<i64, RepoError> => session::append_message;
        fn insert_history_action(agent_id: &str, at_seq: i64, type_name: &str, payload: &str, now: &str) -> Result<(), RepoError> => session::insert_history_action;
        fn materialize_session(session_id: &str, folder: &str, now: &str) -> Result<(), RepoError> => session::materialize_session;
        fn touch_session(session_id: Option<&str>, now: &str) -> Result<(), RepoError> => session::touch_session;
        fn write_input(agent_id: &str, write: InputWrite<'_>, now: &str) -> Result<(), RepoError> => session::write_input;
        fn messages_after(agent_id: &str, after_seq: i64) -> Result<Vec<MessageRow>, RepoError> => session::messages_after;
        fn recent_messages(agent_id: &str, limit: usize) -> Result<Vec<MessageRow>, RepoError> => session::recent_messages;
        fn history_actions(agent_id: &str) -> Result<Vec<HistoryActionRow>, RepoError> => session::history_actions;
        fn history_action_payloads_since(agent_id: &str, from_at_seq: i64) -> Result<Vec<String>, RepoError> => session::history_action_payloads_since;
        fn pending_inputs(agent_id: &str) -> Result<Vec<InputRow>, RepoError> => session::pending_inputs;
        fn has_messages(agent_id: &str) -> Result<bool, RepoError> => session::has_messages;
        fn max_message_seq(agent_id: &str) -> Result<Option<i64>, RepoError> => session::max_message_seq;
        fn session_exists(session_id: &str) -> Result<bool, RepoError> => session::session_exists;
        fn session_folder(session_id: &str) -> Result<Option<String>, RepoError> => session::session_folder;
        fn sessions(folder: Option<&str>) -> Result<Vec<SessionRow>, RepoError> => session::sessions;
    }
    AgentStore {
        fn upsert_sub_agent(agent: NewAgent<'_>, started_at: &str) -> Result<(), RepoError> => agents::upsert_sub_agent;
        fn upsert_main_agent(id: &str, session_id: &str, config: &str, now: &str) -> Result<(), RepoError> => agents::upsert_main_agent;
        fn set_agent_config(id: &str, config: &str, now: &str) -> Result<usize, RepoError> => agents::set_agent_config;
        fn agent_config(id: &str) -> Result<Option<String>, RepoError> => agents::agent_config;
        fn agent_exists(id: &str) -> Result<bool, RepoError> => agents::agent_exists;
        fn update_agent_status(id: &str, status: &str, now: &str) -> Result<(), RepoError> => agents::update_agent_status;
        fn update_agent_summary(id: &str, status: &str, summary: &str, now: &str) -> Result<(), RepoError> => agents::update_agent_summary;
        fn agents_in_session(session_id: &str) -> Result<Vec<AgentRow>, RepoError> => agents::agents_in_session;
        fn recover_interrupted_agents(now: &str) -> Result<usize, RepoError> => agents::recover_interrupted_agents;
    }
    TaskStore {
        fn insert_running_task(id: &str, origin_session: &str, origin_agent: &str, summary: &str, started_at: &str) -> Result<(), RepoError> => tasks::insert_running;
        fn settle_task(id: &str, status: &str, outcome_summary: &str, settled_at: &str) -> Result<(), RepoError> => tasks::settle;
        fn recover_interrupted_tasks(now: &str) -> Result<usize, RepoError> => tasks::recover_interrupted;
        fn delete_tasks(ids: &[String]) -> Result<(), RepoError> => tasks::delete_many;
        fn tasks_in_session(session_id: &str) -> Result<Vec<BackgroundTaskRow>, RepoError> => tasks::list_by_session;
    }
}

db_only_impls! {
    SessionRemoval {
        fn delete_session_facts(session_id: &str, agent_ids: &[String]) -> Result<(), RepoError> => session::delete_session_facts;
    }
    AgentRemoval {
        fn release_agent(id: &str, now: &str) -> Result<(), RepoError> => agents::release_agent;
    }
}

/// 知识索引的读写：按篇替换、四个查询。句柄会跨线程持有（工作空间一份），
/// SqliteDb 的锁让它 Send + Sync
impl SqliteDb {
    /// 按篇替换索引行，同时记下它在哪个文件里；同一路径上原来的文档让位
    pub fn replace_doc(
        &self,
        doc: &crate::DocRows,
        path: &str,
        file: crate::FileFacts,
    ) -> Result<(), RepoError> {
        debug_assert_not_in_transaction("SqliteDb::replace_doc");
        let conn = crate::lock(&self.conn);
        knowledge::replace_doc(&conn, doc, path, file)
    }
    /// 文件换路径或原地重存：只更新路径、时间和大小，不重算行
    pub fn relocate_doc(
        &self,
        doc_id: &str,
        path: &str,
        file: crate::FileFacts,
    ) -> Result<(), RepoError> {
        debug_assert_not_in_transaction("SqliteDb::relocate_doc");
        let conn = crate::lock(&self.conn);
        knowledge::relocate_doc(&conn, doc_id, path, file)
    }
    /// 一篇文档消失了，删掉它的全部行
    pub fn remove_doc(&self, doc_id: &str) -> Result<(), RepoError> {
        debug_assert_not_in_transaction("SqliteDb::remove_doc");
        let conn = crate::lock(&self.conn);
        knowledge::remove_doc(&conn, doc_id)
    }
    /// 清空全部索引行（表与版本号留着）
    pub fn clear_docs(&self) -> Result<(), RepoError> {
        debug_assert_not_in_transaction("SqliteDb::clear_docs");
        let conn = crate::lock(&self.conn);
        knowledge::clear(&conn)
    }
    pub fn doc_by_path(&self, path: &str) -> Result<Option<crate::DocEntry>, RepoError> {
        debug_assert_not_in_transaction("SqliteDb::doc_by_path");
        let conn = crate::lock(&self.conn);
        knowledge::doc_by_path(&conn, path)
    }
    pub fn doc_of_block(&self, block_id: &str) -> Result<Option<String>, RepoError> {
        debug_assert_not_in_transaction("SqliteDb::doc_of_block");
        let conn = crate::lock(&self.conn);
        knowledge::doc_of_block(&conn, block_id)
    }
    pub fn doc_by_id(&self, doc_id: &str) -> Result<Option<crate::DocEntry>, RepoError> {
        debug_assert_not_in_transaction("SqliteDb::doc_by_id");
        let conn = crate::lock(&self.conn);
        knowledge::doc_by_id(&conn, doc_id)
    }
    /// 全部文档，按路径排
    pub fn docs(&self) -> Result<Vec<crate::DocEntry>, RepoError> {
        debug_assert_not_in_transaction("SqliteDb::docs");
        let conn = crate::lock(&self.conn);
        knowledge::docs(&conn)
    }
    /// 按词找：phrase 是全文索引的 MATCH 串（切好的词元拼成的短语，末词可带前缀）。
    /// doc 给了只搜那一篇，limit 超过上限的按上限算
    pub fn search_phrase(
        &self,
        phrase: &str,
        doc: Option<&str>,
        limit: usize,
    ) -> Result<Vec<crate::SearchHit>, RepoError> {
        debug_assert_not_in_transaction("SqliteDb::search_phrase");
        let conn = crate::lock(&self.conn);
        knowledge::search_phrase(&conn, phrase, doc, limit)
    }
    /// 按子串找：正文里出现过 needle 的块，排序和上限同 search_phrase
    pub fn search_text(
        &self,
        needle: &str,
        doc: Option<&str>,
        limit: usize,
    ) -> Result<Vec<crate::SearchHit>, RepoError> {
        debug_assert_not_in_transaction("SqliteDb::search_text");
        let conn = crate::lock(&self.conn);
        knowledge::search_text(&conn, needle, doc, limit)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    use super::*;

    /// 一个 clone 在事务里时，另一个 clone 的读必须等锁，直到提交后才拿到结果
    #[test]
    fn a_second_clone_waits_for_the_transaction_to_commit() {
        let db = crate::init_memory_db();
        let writer = db.clone();
        let reader = db.clone();
        let barrier = Arc::new(Barrier::new(2));
        let committed = Arc::new(AtomicBool::new(false));

        let writer_barrier = barrier.clone();
        let writer_committed = committed.clone();
        let handle = std::thread::spawn(move || {
            writer
                .transaction(|tx| {
                    // 持有连接锁之后才放开主线程，保证下面的读真在事务中间撞上锁
                    writer_barrier.wait();
                    tx.upsert_main_agent("main", "s1", "{}", "2026-01-01T00:00:00Z")?;
                    std::thread::sleep(Duration::from_millis(80));
                    writer_committed.store(true, Ordering::Release);
                    Ok(())
                })
                .expect("事务提交");
        });

        barrier.wait();
        let exists = reader.agent_exists("main").expect("读 agent 行");
        assert!(
            committed.load(Ordering::Acquire),
            "另一个 clone 必须等事务提交后才能进锁"
        );
        assert!(exists, "提交后的那一行读得到");
        handle.join().unwrap();
    }

    /// 闭包内拿 Db clone 调方法会自锁；debug 构建在入口断言拦下，panic 后连接仍可用
    #[cfg(debug_assertions)]
    #[test]
    fn using_a_db_clone_inside_a_transaction_is_caught() {
        let db = crate::init_memory_db();
        let inner = db.clone();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            db.transaction(|_tx| {
                let _ = inner.agent_exists("main");
                Ok(())
            })
        }));
        assert!(outcome.is_err(), "事务闭包里调 Db 方法必须被拦下");
        assert!(
            !db.agent_exists("main").unwrap(),
            "被拦下的事务已回滚，连接毒化恢复后还能用"
        );
    }
}
