//! daemon 注入给 Session 的共享依赖。
//!
//! SessionRegistry 装配：create/load 会话时一次性注入 Session，之后 Session
//! 独立编排（起 loop / 子 agent 池 / 压缩 / 落盘），不再回调 SessionRegistry。
//! 热重载经共享句柄生效：models/hooks 是 Arc（替换内容），池参数是
//! Arc<RwLock>（改值）——Session 读到的永远是当前配置。
//!
//! 持久化两条路：主会话流（首条用户消息触发物化，配置从会话创建时的快照读
//! ——append 回调是 sync 的，不能碰 tokio Mutex）与子 agent 流（裸 append，
//! 键 = agent_id，不进 sessions 索引表）。

use std::path::PathBuf;
use std::sync::Arc;

use crate::agent::catalog::snapshot::CatalogHandle;

use crate::agent::config::AgentConfig;
use crate::agent::context::ContextManagerDeps;
use crate::agent::process::ShellBackend;
use crate::agent::prompt::AssemblyPrompt;
use crate::agent::sessions::settings::{SessionSettingsHandle, load as load_settings};
use crate::agent::storage::{AgentMessageLog, InputPersistFn, MessageSearchHit, PersistFn};

use crate::agent::runtime::RunRecorder;
use crate::agent::runtime::resources::ExecutionResources;
use crate::agent::stats::AgentStats;
use crate::agent::tools::{HistoryQuery, HistoryQuerySource, ToolRegistry};
use crate::repo::Db;

use crate::agent::storage::InputCommand;

pub struct SessionHistoryQuery {
    pub db: Option<Db>,
}

impl HistoryQuerySource for SessionHistoryQuery {
    fn search(&self, query: HistoryQuery) -> Result<Vec<MessageSearchHit>, String> {
        let log_key = if query.agent_id == crate::agent::sessions::MAIN_AGENT_ID {
            crate::repo::agent_repo::main_agent_key(&query.scope_id)
        } else {
            query.agent_id
        };
        AgentMessageLog::new(log_key, self.db.clone()).search_archive(
            &query.query,
            query.limit,
            query.context,
        )
    }
}

#[derive(Clone)]
pub struct SessionDeps {
    /// 持久化句柄（事件写入唯一路径；None = 纯内存场景，事件丢弃）
    pub db: Option<Db>,
    /// 模型目录的快照句柄：路由、压缩模型接口。热重载整份换，读的一方看到的
    /// 要么全旧、要么全新
    pub catalog: CatalogHandle,
    /// 产品设置的快照句柄：池上限、空闲超时、额度、全局策略、harness 表。
    /// 热重载整份换
    pub settings: SessionSettingsHandle,
    /// 钩子的共享句柄：与设置同一来源出生，热重载时换内容；
    /// 运行中的 agent 用时读，改 /hooks 不必重开会话
    pub hooks: wem_agent_core::agent::hook::SharedHooks,
    pub tools: Arc<ToolRegistry>,
    pub stats: Arc<AgentStats>,
    /// 编辑快照的账：编辑工具在它上面开点，记录器在一轮收尾时关点。
    /// 两边必须拿同一份——各 new 一份的话关点落在空表上，永远不会发生
    pub snapshots: Arc<crate::agent::storage::SharedSnapshots>,
    /// 模型可见文案的出口：会话装配时确定一次，组件集与 ExecutionResources
    /// 都拿这一份的克隆（内核里组件集的 prompt 是唯一的家；换文案只换这一处）
    pub prompt: Arc<dyn AssemblyPrompt>,
    /// 环境探针：环境块与文件夹说明书的事实从哪来（本机找 .git、跑 git、带缓存）
    pub probe: Arc<dyn crate::agent::context::EnvironmentProbe>,
    /// 全部会话的数据目录（数据根下的 sessions/）：产物、快照、上传、后台输出都
    /// 按会话 id 落在它下面。由装配方从布局里取，这里不认识数据根
    pub sessions_root: PathBuf,
}

/// 会话装配好的一组执行服务。tasks 与 inbox 和内核能力包、执行资源里是同一份
/// Arc，只有一条来源
pub(crate) struct SessionServices {
    /// 内核执行资源（文件追踪 + 后台钩子 + 产品能力包）
    pub resources: Arc<ExecutionResources>,
    pub tasks: Arc<wem_agent_core::agent::background::BackgroundRegistry>,
    pub executor: Arc<crate::agent::process::ProcessExecutor>,
    pub inbox: Arc<crate::agent::sessions::notice_bus::NoticeBus>,
}

impl SessionDeps {
    /// 产品的上下文管理器工厂：文案、探针、目录快照是会话级共享的，记录器与压缩策略按
    /// 本 agent 给。记录器必须与组件集里的那一个相同——消息记录只有这一条写路径
    pub(crate) fn context_factory(
        &self,
        recorder: Arc<dyn RunRecorder>,
        config: &AgentConfig,
    ) -> Arc<ContextManagerDeps> {
        Arc::new(ContextManagerDeps {
            prompt: self.prompt.clone(),
            probe: self.probe.clone(),
            recorder,
            catalog: self.catalog.clone(),
            compaction: crate::agent::assembly::create_agent::compaction_strategy_of(config),
        })
    }

    /// 会话级执行资源：任务登记、后台执行与文件追踪一次建齐，返回登记表与
    /// 执行器供 Session 自己用（内核的 ExecutionResources 只拿钩子与能力包）
    pub(crate) fn session_execution(
        &self,
        session_id: String,
        change_tx: tokio::sync::broadcast::Sender<String>,
    ) -> SessionServices {
        // 名册变化推给客户端：变化回调只报「变了」，不带内容
        let change_scope = session_id.clone();
        let on_change: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            let _ = change_tx.send(change_scope.clone());
        });
        let inbox = Arc::new(crate::agent::sessions::notice_bus::NoticeBus::new(
            session_id.clone(),
        ));
        let tasks = Arc::new(wem_agent_core::agent::background::BackgroundRegistry::new(
            on_change,
            inbox.clone(),
            self.prompt.clone(),
        ));
        // 持久登记：有库才落（测试态内存自足）
        let ledger: Option<Arc<dyn wem_agent_core::agent::background::BackgroundLedger>> =
            self.db.clone().map(|db| {
                Arc::new(crate::agent::tasks::TaskLedger::new(
                    db,
                    self.sessions_root.join(&session_id),
                )) as Arc<dyn wem_agent_core::agent::background::BackgroundLedger>
            });
        let session_dir = self.sessions_root.join(&session_id);
        let background = Arc::new(crate::agent::process::ProcessExecutor::new(
            session_id,
            tasks.clone(),
            ledger,
            crate::agent::tools::builtin::shell_exec::DEFAULT_FOREGROUND_WAIT,
            session_dir,
            ShellBackend::new(load_settings(&self.settings).shell.as_deref()),
        ));
        let execution = Arc::new(ExecutionResources::new(
            tasks.clone(),
            Arc::new(crate::agent::tools::ToolCapabilities {
                background: background.clone(),
                tasks: tasks.clone(),
                inbox: inbox.clone(),
            }),
        ));
        SessionServices {
            resources: execution,
            tasks,
            executor: background,
            inbox,
        }
    }

    /// 取一份子 Agent 的消息历史。
    /// 追加、重放、删除都归 AgentMessageLog；无 DB 时写入丢弃、读取返回空
    pub(crate) fn agent_message_log(&self, agent_id: &str) -> AgentMessageLog {
        AgentMessageLog::new(agent_id.to_string(), self.db.clone())
    }

    pub(crate) fn main_agent_message_log(
        &self,
        agent_id: &str,
        session_id: &str,
    ) -> AgentMessageLog {
        AgentMessageLog::main(
            agent_id.to_string(),
            session_id.to_string(),
            self.db.clone(),
        )
    }

    pub(crate) fn main_persist_fn(&self, main_agent_id: String, session_id: String) -> PersistFn {
        let stream = self.main_agent_message_log(&main_agent_id, &session_id);
        Arc::new(move |write| stream.write(&write).map(|_| ()))
    }

    /// 子 agent 流的 persist：裸追加（键 = agent_id 固化进闭包；
    /// 不进 sessions 索引表、无物化）
    pub(crate) fn sub_persist_fn(&self, agent_id: String) -> PersistFn {
        let stream = self.agent_message_log(&agent_id);
        Arc::new(move |write| stream.write(&write).map(|_| ()))
    }

    pub(crate) fn main_input_persist_fn(
        &self,
        main_agent_id: String,
        session_id: String,
    ) -> InputPersistFn {
        let stream = self.main_agent_message_log(&main_agent_id, &session_id);
        Arc::new(move |command: InputCommand| stream.write_input(&command))
    }

    pub(crate) fn sub_input_persist_fn(&self, agent_id: String) -> InputPersistFn {
        let stream = self.agent_message_log(&agent_id);
        Arc::new(move |command: InputCommand| stream.write_input(&command))
    }

    pub(crate) fn history_query_source(&self) -> Arc<dyn HistoryQuerySource> {
        Arc::new(SessionHistoryQuery {
            db: self.db.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::message::AgentMessage;

    #[test]
    fn history_query_resolves_the_log_by_agent_id() {
        let db = crate::repo::init_memory_db();
        AgentMessageLog::new(
            crate::repo::agent_repo::main_agent_key("session-1"),
            Some(db.clone()),
        )
        .append(&AgentMessage::user("main-only-needle"))
        .unwrap();
        AgentMessageLog::new("agent-sub".into(), Some(db.clone()))
            .append(&AgentMessage::user("sub-only-needle"))
            .unwrap();
        let source = SessionHistoryQuery { db: Some(db) };

        let main = source
            .search(HistoryQuery {
                scope_id: "session-1".into(),
                agent_id: crate::agent::sessions::MAIN_AGENT_ID.into(),
                query: "main-only-needle".into(),
                limit: 10,
                context: 0,
            })
            .unwrap();
        let sub = source
            .search(HistoryQuery {
                scope_id: "session-1".into(),
                agent_id: "agent-sub".into(),
                query: "sub-only-needle".into(),
                limit: 10,
                context: 0,
            })
            .unwrap();

        assert_eq!(main.len(), 1);
        assert_eq!(sub.len(), 1);
        assert!(
            source
                .search(HistoryQuery {
                    scope_id: "session-1".into(),
                    agent_id: crate::agent::sessions::MAIN_AGENT_ID.into(),
                    query: "sub-only-needle".into(),
                    limit: 10,
                    context: 0,
                })
                .unwrap()
                .is_empty()
        );
    }
}
