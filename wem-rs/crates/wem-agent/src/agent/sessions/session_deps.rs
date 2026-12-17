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

use std::sync::Arc;
use tokio_util::sync::CancellationToken;

use crate::agent::context::{ContextCompactor, ContextPolicy, ContextProjector};

use crate::agent::endpoints::{AgentConfigTable, RegisteredRouter};
use crate::agent::sessions::runtime_config::ConfigSnapshot;

use crate::agent::ledger::{InputPersistFn, PersistFn};
use crate::agent::prompt_text::PromptText;
use crate::agent::runtime::RuntimeDeps;
use crate::agent::runtime::resources::ExecutionResources;
use crate::agent::tools::tool_stats::AgentStats;
use crate::agent::tools::{
    EventSink, HistoryQuery, HistoryQuerySource, HistoryRecord as ToolHistoryRecord,
    HistorySearchHit as ToolHistorySearchHit, ToolRegistry,
};
use crate::repo::Db;

use super::agent_message_log::{AgentMessageLog, MessageRecord, MessageSearchHit};
use crate::agent::ledger::InputCommand;

struct SessionHistoryQuery {
    db: Option<Db>,
}

impl HistoryQuerySource for SessionHistoryQuery {
    fn search(&self, query: HistoryQuery) -> Result<Vec<ToolHistorySearchHit>, String> {
        let log_key = if query.agent_id == crate::agent::sessions::MAIN_AGENT_ID {
            crate::repo::agent_repo::main_agent_key(&query.scope_id)
        } else {
            query.agent_id
        };
        let hits = AgentMessageLog::new(log_key, self.db.clone()).search_archive(
            &query.query,
            query.limit,
            query.context,
        )?;
        Ok(hits.into_iter().map(to_tool_hit).collect())
    }
}

fn to_tool_hit(hit: MessageSearchHit) -> ToolHistorySearchHit {
    ToolHistorySearchHit {
        hit: to_tool_record(hit.hit),
        before: hit.before.into_iter().map(to_tool_record).collect(),
        after: hit.after.into_iter().map(to_tool_record).collect(),
    }
}

fn to_tool_record(record: MessageRecord) -> ToolHistoryRecord {
    ToolHistoryRecord {
        seq: record.seq,
        created_at_ms: record.created_at_ms,
        message: record.message,
    }
}

#[derive(Clone)]
pub struct SessionDeps {
    /// 持久化句柄（事件写入唯一路径；None = 纯内存场景，事件丢弃）
    pub db: Option<Db>,
    /// 全局生效配置：模型路由、钩子、池上限、空闲超时、上下文额度。
    /// 热重载整体换一份，读的一方看到的是同一版本（不会新模型配旧钩子）
    pub config: ConfigSnapshot,
    pub tools: Arc<ToolRegistry>,
    pub stats: Arc<AgentStats>,
    /// 上下文策略全局默认（AgentConfig.context_policy 按 agent 覆盖）
    pub global_policy: ContextPolicy,
    /// 模型可见文案的出口：会话装配时确定一次，RuntimeDeps 与 ExecutionResources
    /// 都拿这一份的克隆（内核里 RuntimeDeps.prompt 是唯一的家；换文案只换这一处）
    pub prompt: Arc<dyn PromptText>,
    /// 环境探针：环境块与文件夹说明书的事实从哪来（本机找 .git、跑 git、带缓存）
    pub probe: Arc<dyn wem_agent_core::agent::context::EnvironmentProbe>,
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
                Arc::new(crate::agent::tasks::TaskLedger::new(db, session_id.clone()))
                    as Arc<dyn wem_agent_core::agent::background::BackgroundLedger>
            });
        let background = Arc::new(crate::agent::process::ProcessExecutor::new(
            session_id,
            tasks.clone(),
            ledger,
            crate::agent::tools::builtin::shell_exec::DEFAULT_FOREGROUND_WAIT,
        ));
        // 持久化：daemon 重启（客户端全断 10 秒退休）后，agent 对「读过/写过
        // 哪些文件」的记忆不清零——重启后继续打补丁不需要从头重读每个文件
        //（file_tracker.rs 的 persist 注释）
        let execution = Arc::new(ExecutionResources::new(
            Arc::new(
                crate::agent::tools::file_tracker::FileReadTracker::persistent(Arc::new(
                    crate::agent::sessions::fingerprint_store::FileFingerprintStore::at_data_root(),
                )),
            ),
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
    pub(crate) fn agent_message_log(
        &self,
        agent_id: &str,
    ) -> super::agent_message_log::AgentMessageLog {
        super::agent_message_log::AgentMessageLog::new(agent_id.to_string(), self.db.clone())
    }

    pub(crate) fn main_agent_message_log(
        &self,
        agent_id: &str,
        session_id: &str,
    ) -> super::agent_message_log::AgentMessageLog {
        super::agent_message_log::AgentMessageLog::main(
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

    fn history_query_source(&self) -> Arc<dyn HistoryQuerySource> {
        Arc::new(SessionHistoryQuery {
            db: self.db.clone(),
        })
    }

    /// 从执行上下文构造 runtime 依赖。主/子共用模型、工具、执行服务、hooks
    /// 和统计；事件出口、会话令牌与持久化目标由调用方决定，投影与压缩用引擎
    /// 的默认实现。agent_id 是装配方自己的身份：按它定角色，角色决定上下文
    /// 额度取哪一档、工具面拿哪一份
    pub(crate) fn runtime_deps(
        &self,
        sink: Arc<dyn EventSink>,
        persist_fn: PersistFn,
        input_persist_fn: InputPersistFn,
        execution: Arc<ExecutionResources>,
        artifacts: Arc<dyn crate::agent::tools::ArtifactStore>,
        edit_snapshots: Arc<dyn crate::agent::tools::EditSnapshotStore>,
        session_cancel: CancellationToken,
        configs: &AgentConfigTable,
        main_config_key: &str,
        agent_config: &crate::agent::config::AgentConfig,
        agent_id: &str,
        enabled_sources: std::sync::Arc<std::sync::RwLock<Vec<String>>>,
    ) -> RuntimeDeps {
        let kind = crate::agent::sessions::role_of(agent_id);
        let current = crate::agent::sessions::runtime_config::load(&self.config);
        let compact_api = compaction_api_of(&current, agent_config).map(|(_, api)| api);
        // 两档额度在这里定档：内核只收算好的一个数
        let context_max_tokens = current.context_limits.max_tokens_for(kind);
        RuntimeDeps {
            // 会话主 agent 不给关联键（内核据此知道它没有上级）；子 agent 拿自己的 id
            agent_id: (kind == crate::agent::AgentKind::Sub).then(|| agent_id.to_string()),
            router: Arc::new(RegisteredRouter::new(
                self.config.clone(),
                configs.clone(),
                main_config_key.to_string(),
            )),
            compaction_protocol: compact_api,
            compaction: compaction_strategy_of(agent_config),
            working_dir: agent_config.working_dir.clone(),
            budget_tokens: agent_config.budget_tokens,
            context_max_tokens,
            allowed_tools: agent_config.allowed_tools.clone(),
            system_prompt_override: agent_config.system_prompt_override.clone(),
            tools: self.tools.clone(),
            execution,
            artifact_store: artifacts,
            edit_snapshots,
            globals: Arc::new(crate::agent::sessions::runtime_config::SessionGlobals(
                self.config.clone(),
            )),
            stats: self.stats.clone(),
            sink,
            projector: Arc::new(ContextProjector),
            transform: Arc::new(ContextCompactor::new(persist_fn.clone(), session_cancel)),
            surface: Arc::new(
                crate::agent::sessions::agent_tools::SessionToolSurface::new(enabled_sources, kind),
            ),
            prompt: self.prompt.clone(),
            probe: self.probe.clone(),
            // 本产品的敏感名：配置目录 .wem（权限规则、hooks、commands 都在里面）
            // 与配置文件 wem.json。名字是产品约定，内核只按它做路径判定
            sensitive_files: vec![
                wem_layout::CONFIG_DIR_NAME.to_string(),
                wem_layout::CONFIG_FILE_NAME.to_string(),
            ],
            persist_fn,
            input_persist_fn,
            history: self.history_query_source(),
        }
    }
}

/// 压缩这一路用的模型接口：配了 `[agent].compaction.model` 就按那个选择造接口
///（模型接口必须与模型成对——沿用本轮的接口调别家模型只会反复 400）；
/// 没配或造不出 = None，沿用本轮
fn compaction_api_of(
    current: &crate::agent::sessions::runtime_config::RuntimeConfig,
    agent_config: &crate::agent::config::AgentConfig,
) -> Option<(String, Arc<dyn wem_agent_core::model_api::ModelApi>)> {
    let selection = current.compaction_selection.clone()?;
    current
        .catalog
        .resolve_selection(
            &selection,
            agent_config.temperature,
            agent_config.thinking.as_deref(),
            None,
        )
        .ok()
        .map(|(endpoint, _, api)| (endpoint, api))
}

/// 压缩策略按 agent 自己那份配置选：harness 配置在装配时把名字落在这里，
/// 没配就是 core 的阈值策略。名字认不出来只可能是手改了库里的行，退回默认并留痕
fn compaction_strategy_of(
    agent_config: &crate::agent::config::AgentConfig,
) -> Arc<dyn wem_agent_core::agent::context::compaction::CompactionStrategy> {
    let Some(name) = agent_config.compaction_strategy.as_deref() else {
        return Arc::new(wem_agent_core::agent::context::compaction::ThresholdStrategy::default());
    };
    crate::agent::harness::compaction_strategy(name).unwrap_or_else(|| {
        tracing::warn!(strategy = name, "不认识的压缩策略名，退回阈值策略");
        Arc::new(wem_agent_core::agent::context::compaction::ThresholdStrategy::default())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::endpoints::Catalog;
    use crate::agent::ledger::LedgerMessage;

    /// 配了 `[agent].compaction.model` 就按它造接口（接口与模型成对）；没配 = None
    #[test]
    fn compaction_model_switches_the_compaction_provider() {
        use wem_agent_core::model_api::{EndpointConfig, ModelApi};

        let compact_provider: std::sync::Arc<dyn ModelApi> = std::sync::Arc::new(
            wem_agent_core::model_api::api::chat::OpenaiCompletions::new(EndpointConfig::default()),
        );
        let routed = compact_provider.clone();
        let registry = Catalog::from_endpoints_with(
            vec![(
                EndpointConfig::default(),
                crate::agent::endpoints::EndpointInfo {
                    models: vec![crate::agent::endpoints::declaration::test_model(
                        "cheap-1", None,
                    )],
                    ..crate::agent::endpoints::EndpointInfo::blank("mock")
                },
            )],
            std::sync::Arc::new(move |_: &EndpointConfig| routed.clone()),
        )
        .expect("测试注册表");

        let mut config = crate::agent::config::AgentConfig::default();
        config.temperature = 0.3;
        let runtime = |selection: Option<crate::agent::endpoints::ModelSelection>| {
            crate::agent::sessions::runtime_config::RuntimeConfig {
                catalog: registry.clone(),
                hooks: crate::agent::hook::HookEngine::new(vec![]),
                max_sub_agents: 10,
                idle_timeout_secs: 300,
                context_limits: Default::default(),
                harness: Default::default(),
                compaction_selection: selection,
            }
        };

        let (endpoint, _chosen) = compaction_api_of(
            &runtime(Some(crate::agent::endpoints::ModelSelection {
                path: crate::agent::endpoints::ModelSelectionPath::Endpoint("mock".to_string()),
                model: "cheap-1".to_string(),
            })),
            &config,
        )
        .expect("配了就有模型接口");
        assert_eq!(
            endpoint, "mock",
            "压缩用的必须按压缩模型自己的选择报端点：{endpoint}"
        );

        assert!(
            compaction_api_of(&runtime(None), &config).is_none(),
            "没配 compression.model 就不另造接口（沿用本轮）"
        );
    }

    /// 没配压缩模型 = 压缩这一路用会话模型（不另造接口，None 让内核沿用本轮）
    #[test]
    fn compaction_api_defaults_to_the_session_model() {
        let registry = Catalog::from_endpoints(vec![(
            wem_agent_core::model_api::EndpointConfig::default(),
            crate::agent::endpoints::EndpointInfo {
                models: vec![crate::agent::endpoints::declaration::test_model(
                    "session-model",
                    None,
                )],
                ..crate::agent::endpoints::EndpointInfo::blank("mock")
            },
        )])
        .expect("测试注册表");

        let config = crate::agent::config::AgentConfig {
            model: "session-model".into(),
            ..Default::default()
        };
        let runtime = crate::agent::sessions::runtime_config::RuntimeConfig {
            catalog: registry,
            hooks: crate::agent::hook::HookEngine::new(vec![]),
            max_sub_agents: 10,
            idle_timeout_secs: 300,
            context_limits: Default::default(),
            harness: Default::default(),
            compaction_selection: None,
        };
        assert!(
            compaction_api_of(&runtime, &config).is_none(),
            "缺省用会话模型：不另造接口，None 让压缩沿用本轮"
        );
    }

    #[test]
    fn history_query_resolves_the_log_by_agent_id() {
        let db = crate::repo::init_memory_db();
        AgentMessageLog::new(
            crate::repo::agent_repo::main_agent_key("session-1"),
            Some(db.clone()),
        )
        .append(&LedgerMessage::user("main-only-needle"))
        .unwrap();
        AgentMessageLog::new("agent-sub".into(), Some(db.clone()))
            .append(&LedgerMessage::user("sub-only-needle"))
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
