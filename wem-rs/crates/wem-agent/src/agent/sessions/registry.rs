//! SessionRegistry — 会话表 + 生命周期 + 装配点 + 全局资源与全局操作
//!
//! 本文件是 SessionRegistry 概念里「集合」的那一半，按分栏组织：
//! - 会话表与生命周期：create / load（惰性装载）/ get / destroy / unload（显式与
//!   闲置）/ list，外加卸载后停泊的会话通道
//! - 装配：构造 SessionDeps 与 Session 私有执行资源
//! - 全局操作：reload_config / list_models / stats
//!
//! 单个会话自己的事 Session 答（session.rs）；RPC / 直连的会话级入口（装载 +
//! 错误翻译 + 落到 Session）在 commands.rs；监听循环在 watchers.rs（独立函数）、
//! 工具回调路由在 control.rs。设计要点：
//! - 创建写入 agents 当前状态；列表索引行等首条用户消息才物化
//! - 冷启动：daemon 重启后不预装载任何会话；load_session 按需从消息历史派生
//! - 闲置：超过 idle_timeout 没人碰、又没有活没做完的会话，由维护循环换出内存；
//!   通道停泊在这里、订阅不断，下次有人来按需重建并认领
//! - 崩溃中断：轮次边界不写日志，按消息序列尾部推断

use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use dashmap::DashMap;
use tokio::sync::Mutex;

use crate::agent::catalog::ModelSettings;
use crate::agent::catalog::snapshot::{
    CatalogSnapshot, load as load_catalog, replace as replace_catalog,
};
use crate::agent::config::AgentConfig;
use crate::agent::events::event_stream::AgentEventStream;
use crate::agent::prompt::DefaultPrompt;
use crate::agent::sessions::model_selector::AgentConfigTable;
use crate::agent::sessions::settings::{
    SessionSettings, load as load_settings, replace as replace_settings,
};
use crate::repo::agent_repo::main_agent_key;

use super::catalog::SessionCatalog;
use super::channels::SessionChannels;
use super::control::SessionControl;
use super::session::Session;
use super::session_deps::SessionDeps;
use super::types::ReloadSummary;

use crate::repo::session_repo::SessionSummary;

/// 停泊表的容量。停泊只为还挂着的订阅者存在，正常用法下它就是「一条连接打开过、
/// 且此刻闲置」的会话数；没有上限的话，一个只订阅不退订的客户端能让它无限长。
/// 每份停泊通道带着一条实时广播缓冲（256 槽，按整条事件的大小预留）和一个
/// 补发环（512 条），合计百 KB 出头——128 份封顶在十几 MB。到了上限就不卸载
///（会话照常驻留），而不是挤掉别人的通道：被挤掉的订阅者会静默失联，宁可
/// 少省这一份内存
const PARKED_CHANNELS_LIMIT: usize = 128;

pub struct SessionRegistry {
    /// 全部活跃会话（与 SessionControl / watchers 共享句柄）
    catalog: SessionCatalog,
    /// 每个 session id 一把生命周期互斥门：load / unload / destroy 三件事
    /// 在同一门内串行（并发惰性装载不重复重投输入、销毁不与装载交错）。
    /// 门按参与者计数，最后一个离开者删除表项——表项不能随会话生命周期
    /// 长期驻留，否则退休判定会被历史 id 永久占用。
    session_gates: Arc<DashMap<String, Arc<SessionGate>>>,
    /// 正在门内做装载 / 卸载 / 销毁事务的 id 数量。退休判定看计数而不是
    /// 门表是否非空——空表是常态，计数归零才代表没有生命周期事务在途。
    gates_active: Arc<std::sync::atomic::AtomicUsize>,
    /// 卸载后留下的会话通道（事件流 + 元数据），按会话 id。订阅归连接所有，
    /// 不随 Session 对象消亡：停泊在这里，会话重建时认领（同一个纪元、序号
    /// 接着走），没人订阅的由维护循环回收。表里的会话一定不在内存里
    ///（装载的第一步就是把它认领走）
    parked: DashMap<String, SessionChannels>,
    /// 执行上下文：装配源（create/load 注入 Session）+ 全局操作的数据面
    deps: SessionDeps,
    /// 全局助手会话的工作区锚点（产品的 ~/.wem/workspace）：由装配方从布局里取。
    /// 全局助手没有文件夹，相对路径的草稿落在这里；请求方给的 working_dir 对它无意义
    assistant_working_dir: PathBuf,
}

/// 会话生命周期互斥门（load / unload / destroy 共用）。
struct SessionGate {
    lock: tokio::sync::Mutex<()>,
    users: std::sync::atomic::AtomicUsize,
}

impl SessionGate {
    fn new() -> Self {
        Self {
            lock: tokio::sync::Mutex::new(()),
            users: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

/// 会话门参与票：持有者参与同一个 session 的生命周期串行化，Drop 时撤销
/// 参与计数；最后一个参与者负责摘除门表项。
struct SessionTicket {
    gates: Arc<DashMap<String, Arc<SessionGate>>>,
    active: Arc<std::sync::atomic::AtomicUsize>,
    id: String,
    gate: Arc<SessionGate>,
}

impl SessionTicket {
    async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.gate.lock.lock().await
    }
}

impl Drop for SessionTicket {
    fn drop(&mut self) {
        self.gate
            .users
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        self.active
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        // users 的递减与摘表必须让 entry 分片锁做线性化：若新的参与者已在
        // 取得门之后递增 users，remove_if 会看到非零而保留表项。
        self.gates.remove_if(&self.id, |_, gate| {
            std::sync::Arc::ptr_eq(gate, &self.gate)
                && gate.users.load(std::sync::atomic::Ordering::Acquire) == 0
        });
    }
}

impl SessionRegistry {
    pub(crate) fn commands(&self) -> super::commands::SessionCommandService<'_> {
        super::commands::SessionCommandService::new(self)
    }

    /// 无 DB 构造（测试/内存）：默认目录与设置。data_root 是指纹文件与会话数据的
    /// 落点，assistant_working_dir 是全局助手的工作区——两处都由调用方给，
    /// 这里不认识机器布局
    pub fn new(data_root: &Path, assistant_working_dir: &Path) -> Self {
        Self::assemble(
            None,
            CatalogSnapshot::default(),
            SessionSettings::default(),
            crate::agent::tools::ToolRegistry::new(),
            data_root,
            assistant_working_dir,
        )
    }

    /// 带 DB 构造（daemon）：启动时修复未闭合 loop，不做预装载（冷启动）。
    /// 目录快照由调用方经 CatalogSnapshot::build 造好——与热重载同一条路，
    /// 启动与重载读到的才是同一版目录、压缩选择与策略默认。
    /// data_root 与 assistant_working_dir 的约定同 new
    pub fn with_db(
        db: crate::repo::Db,
        catalog: CatalogSnapshot,
        settings: SessionSettings,
        tools: crate::agent::tools::ToolRegistry,
        data_root: &Path,
        assistant_working_dir: &Path,
    ) -> Self {
        Self::assemble(
            Some(db),
            catalog,
            settings,
            tools,
            data_root,
            assistant_working_dir,
        )
    }

    fn assemble(
        db: Option<crate::repo::Db>,
        catalog: CatalogSnapshot,
        settings: SessionSettings,
        tools: crate::agent::tools::ToolRegistry,
        data_root: &Path,
        assistant_working_dir: &Path,
    ) -> Self {
        // 与 daemon 启动时建的目录骨架（ensure_layout）同一布局：会话数据都在数据根的 sessions/ 下
        let sessions_root = data_root.join("sessions");
        let session_catalog = SessionCatalog::new();
        // 会话域的 agent 工具在装配期注册：构造时捕获控制回调，
        // 不经 ToolContext——工具系统对子 agent 的知识为零。
        // 注册必须发生在 registry 被 Arc 共享之前
        let control: Arc<dyn super::agent_tools::AgentControl> =
            Arc::new(SessionControl(session_catalog.shared_map()));
        // 指纹追踪的持久化：daemon 重启（客户端全断 10 秒退休）后，agent 对
        // 「读过/写过哪些文件」的记忆不清零——接着打补丁不需要从头重读每个文件
        let file_tracker: Arc<dyn crate::agent::storage::ReadTracker> =
            Arc::new(crate::agent::storage::FileReadTracker::persistent(
                Arc::new(crate::agent::storage::FileFingerprintStore::at(data_root)),
            ));
        let snapshots = Arc::new(crate::agent::storage::SharedSnapshots::new(&sessions_root));
        let hooks = wem_agent_core::agent::hook::SharedHooks::new(Arc::new(
            wem_agent_core::agent::hook::HookEngine::new(
                settings.hooks.clone().into_iter().map(Into::into).collect(),
            ),
        ));
        // 工具说明按启动时这一份 shell 写；执行器在每个会话装配时按当时的设置解析
        let shell = settings.shell.clone();
        let deps = SessionDeps {
            db,
            catalog: crate::agent::catalog::snapshot::handle(catalog),
            settings: crate::agent::sessions::settings::handle(settings),
            hooks,
            tools: Arc::new(tools),
            stats: Arc::new(crate::agent::stats::AgentStats::new()),
            snapshots,
            prompt: Arc::new(DefaultPrompt),
            probe: Arc::new(crate::agent::context::probe::GitProbe::new(data_root)),
            sessions_root,
        };
        // 具体工具由业务装配：平台不注册任何工具，这里把内置工具一次补齐。
        // 注册必须发生在 registry 被 Arc 共享之前；编辑工具持有的追踪器与
        // history_search 持有的查询源在这里交进去
        super::super::tools::builtin::register(
            &deps.tools,
            deps.history_query_source(),
            file_tracker,
            deps.snapshots.clone(),
            deps.prompt.clone(),
            shell.as_deref(),
        );
        super::agent_tools::register_agent_tools(&deps.tools, control);
        Self {
            catalog: session_catalog,
            session_gates: Arc::new(DashMap::new()),
            gates_active: Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            parked: DashMap::new(),
            deps,
            assistant_working_dir: assistant_working_dir.to_path_buf(),
        }
    }

    // ─── 会话表句柄（watchers / control 并发访问用）──────────

    pub fn sessions_map(&self) -> Arc<DashMap<String, Arc<Session>>> {
        self.catalog.shared_map()
    }

    /// 空闲多久自动释放内存（热重载共享）：子 Agent 休眠与会话闲置卸载共用
    /// 这一个数——两件事说的是同一句话「闲着就别占内存」
    pub fn idle_timeout(&self) -> Duration {
        Duration::from_secs(load_settings(&self.deps.settings).idle_timeout_secs)
    }

    /// 全局工具池。MCP 等外部来源运行期刷新时复用同一个句柄。
    pub fn tool_registry(&self) -> Arc<crate::agent::tools::ToolRegistry> {
        self.deps.tools.clone()
    }

    // ─── 会话表与生命周期 ────────────────────────────────────

    /// 新建会话：分配 id，并在 agents 表写 main 当前状态与配置；
    /// 列表索引行等首条用户消息才物化。
    /// 默认成员：user + 一个主 agent（带能力配置，随消息历史持久化）
    pub fn create_session(&self, config: AgentConfig) -> Result<String, String> {
        let id = uuid::Uuid::new_v4().to_string();
        // 全局助手：归属 NULL（不进文件夹列表），锚点强制 ~/.wem/workspace
        //（首次创建即落盘；请求方传的 working_dir 对助手无意义，忽略）
        let mut config = config;
        // allowed_tools 保留为筛选策略；每个 Step 再与工具箱解析成 AgentToolSet。
        if config.is_global {
            let ws = self.assistant_working_dir.clone();
            std::fs::create_dir_all(&ws).map_err(|e| format!("创建全局助手工作目录失败：{e}"))?;
            config.working_dir = ws;
        }
        let main_agent_id = main_agent_key(&id);
        if let Some(db) = self.deps.db.as_ref() {
            crate::repo::agent_repo::insert_main(db, &main_agent_id, &id, &config)
                .map_err(|e| format!("保存主 Agent 配置失败：{e}"))?;
        }
        let folder = Session::derive_folder(&config);
        self.assemble_session(
            id.clone(),
            config,
            folder,
            Vec::new(),
            SessionChannels::fresh(self.new_main_stream(&id)),
        );
        Ok(id)
    }

    /// 主 Agent 的事件流：带着主 Agent 消息记录的入口，补发工具事件时回消息记录取正文
    fn new_main_stream(&self, session_id: &str) -> AgentEventStream {
        AgentEventStream::new_with_ledger_and_normalizer(
            session_id,
            crate::agent::sessions::MAIN_AGENT_ID,
            self.deps
                .main_agent_message_log(&main_agent_key(session_id), session_id)
                .tool_call_ledger(),
            crate::agent::tools::args_normalizer(self.deps.tools.clone()),
        )
    }

    /// 装配会话（create/load 共用）：配置规整后的 AgentConfig + 重放产物 →
    /// 建 runtime + 起事件转发 + 入表。通道随传入的来：新会话是全新的纪元，
    /// 重建的会话认领停泊的那一份。交回的通道里还剩没被认领的子 Agent 流，
    /// 由调用方接着交给成员恢复
    fn assemble_session(
        &self,
        id: String,
        config: AgentConfig,
        folder: Option<String>,
        viewed: Vec<crate::agent::message::AgentMessage>,
        channels: SessionChannels,
    ) -> SessionChannels {
        let session_cancel = tokio_util::sync::CancellationToken::new();
        let main_agent_id = main_agent_key(&id);
        let event_tx = channels.main();
        let metadata_tx = channels.metadata();
        let services = self.deps.session_execution(id.clone(), metadata_tx.clone());
        let artifacts = Arc::new(crate::agent::storage::FileArtifactStore::new(
            &self.deps.sessions_root,
            &id,
        ));
        // 会话绑定实例：RPC 侧的列表 / 恢复用它（工具侧的注册表实例在 assemble）
        let snapshots = Arc::new(crate::agent::storage::SnapshotStore::new(
            &self.deps.sessions_root,
            &id,
        ));
        // 逐 agent 的活配置表：本轮先写入主 agent 的配置，路由器与会话共享同一份
        let configs = AgentConfigTable::empty();
        configs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(main_agent_id.clone(), config.clone());
        // 已启用的可选来源：会话级、与工具面共享同一份
        let enabled_sources = Arc::new(RwLock::new(config.enabled_sources.clone()));
        let persist_fn = self.deps.main_persist_fn(main_agent_id.clone(), id.clone());
        let settings = load_settings(&self.deps.settings);
        let recorder = Arc::new(crate::agent::storage::SessionRecorder::new(
            persist_fn.clone(),
            self.deps
                .main_input_persist_fn(main_agent_id.clone(), id.clone()),
            self.deps.snapshots.clone(),
            id.clone(),
            crate::agent::sessions::MAIN_AGENT_ID.to_string(),
        ));
        // 主 agent 的组件：会话级共享的几样（工具箱、执行资源、统计、文案、钩子、产物存储）
        // 与本 agent 自己的几样（记录器、事件流、工具面、模型路由、权限引擎）
        let mut components = wem_agent_core::agent::runtime::ComponentSet::new(
            Arc::new(crate::agent::sessions::model_selector::ConfigSelector::new(
                self.deps.catalog.clone(),
                configs.clone(),
                main_agent_id.clone(),
            )),
            self.deps.context_factory(recorder.clone(), &config),
            self.deps.prompt.clone(),
        );
        components.tools = self.deps.tools.clone();
        components.execution = services.resources.clone();
        // 主 agent 出生：权限引擎由业务装配（全局 + 文件夹配置在这里加载）
        components.permission = Arc::new(Mutex::new(crate::agent::permission::engine_for(
            &config.working_dir,
        )));
        components.recorder = recorder;
        components.sink = Arc::new(event_tx.clone());
        components.stats = self.deps.stats.clone();
        components.hooks = self.deps.hooks.clone();
        components.artifacts = artifacts.clone();
        components.surface = Arc::new(
            crate::agent::sessions::tool_surface::SessionToolSurface::new(
                enabled_sources.clone(),
                crate::agent::AgentKind::Main,
            ),
        );
        let main_agent = crate::agent::assembly::create_agent(
            &config,
            crate::agent::assembly::AgentIdentity {
                id: crate::agent::sessions::MAIN_AGENT_ID.to_string(),
                agent_key: None,
                initial_context: viewed,
                user_context: wem_agent_core::agent::runtime::UserContext::default(),
                scope_cancel: session_cancel.clone(),
                context_max_tokens: settings
                    .context_limits
                    .max_tokens_for(crate::agent::AgentKind::Main),
                window: load_catalog(&self.deps.catalog)
                    .catalog
                    .resolve_window(&config.model)
                    .1,
                global_policy: settings.context_policy.clone(),
            },
            components,
        );
        // 会话存的是运行时（审批、投递、休眠都经它）；句柄上其余动作用不着
        let main_runtime = main_agent.runtime().clone();
        let session = Arc::new(Session::new(super::session::SessionInit {
            id: id.clone(),
            configs,
            enabled_sources,
            folder,
            session_cancel,
            main_runtime,
            event_tx,
            metadata_tx,
            execution: services.resources,
            tasks: services.tasks,
            inbox: services.inbox,
            background: services.executor,
            artifacts,
            snapshots,
            deps: self.deps.clone(),
        }));
        session.start_task_notifications();
        session.watch_tool_changes();
        self.catalog.insert(id, session);
        channels
    }

    /// 惰性装载：DB 有此会话且不在内存 → 重放消息历史恢复 → 驻留。
    /// 已活跃直接成功；DB 无此会话返回 false。消息投影在主 agent 的
    /// ContextManager 里，要内容走 agent_history / agent_snapshot
    pub async fn load_session(&self, id: &str) -> bool {
        if self
            .get_session(id)
            .is_some_and(|session| !session.is_closing())
        {
            return true;
        }
        let ticket = self.begin_session_gate(id);
        let _gate_guard = ticket.lock().await;
        if let Some(session) = self.get_session(id) {
            return !session.is_closing();
        }
        self.load_session_locked(id)
    }

    /// 会话门内的事务体。调用方负责持有本次 SessionTicket 的互斥锁；
    /// 事务的所有提前返回都由 ticket 的 Drop 收口。
    fn load_session_locked(&self, id: &str) -> bool {
        let Some(db) = self.deps.db.as_ref() else {
            return false;
        };
        // 索引行存在（正常）或有消息历史（孤儿：创建后从未发消息、索引行缺）都
        // 装载；孤儿顺带补物化——重启后的 /resume 从此够得到它
        let indexed = match crate::repo::session_repo::exists(db, id) {
            Ok(indexed) => indexed,
            Err(error) => {
                tracing::error!(session = %id, %error, "装载会话：读取索引失败");
                return false;
            }
        };
        let main_agent_id = main_agent_key(id);
        let has_config = crate::repo::agent_repo::exists(db, &main_agent_id);
        let stored_folder = match crate::repo::session_repo::session_folder(db, id) {
            Ok(None) => None,
            Ok(Some(folder)) => Some((!folder.is_empty()).then_some(folder)),
            Err(error) => {
                tracing::error!(session = %id, %error, "装载会话：读取会话归属失败");
                return false;
            }
        };
        let has_messages = match crate::repo::session_repo::has_messages(db, &main_agent_id) {
            Ok(has_messages) => has_messages,
            Err(error) => {
                tracing::error!(session = %id, %error, "装载会话：读取消息存在性失败");
                return false;
            }
        };
        let orphan = !indexed && (has_config || has_messages);
        if !indexed && !orphan {
            return false;
        }
        if orphan
            && let Err(error) = crate::repo::session_repo::materialize(
                db,
                &main_agent_id,
                id,
                &crate::time::now_iso(),
            )
        {
            // 物化失败不阻断装载（会话本体可用），但索引行仍缺——留痕：
            // 重启后 /resume 依旧看不到它，排查至少有迹可循
            tracing::warn!(session = %id, %error, "孤儿会话索引物化失败：装载继续，列表暂缺此会话");
        }
        // 恢复 = 从表实例化：当前配置表恢复配置；日志派生失败时拒绝装载，
        // 不把坏流伪装成空会话
        let history = self.deps.main_agent_message_log(&main_agent_id, id);
        let snapshot_store =
            crate::agent::storage::SnapshotStore::new(&self.deps.sessions_root, id);
        let pending_restore = match snapshot_store.pending_restore() {
            Ok(intent) => intent,
            Err(error) => {
                tracing::error!(session = %id, %error, "恢复意向不可读，拒绝装载会话");
                return false;
            }
        };
        if let Some(intent) = pending_restore {
            let committed =
                match history.rewind_committed_after(intent.target_seq, intent.before_seq) {
                    Ok(committed) => committed,
                    Err(error) => {
                        tracing::error!(
                            session = %id,
                            %error,
                            "恢复未完成的回退前无法确认日志状态"
                        );
                        return false;
                    }
                };
            if let Err(error) = snapshot_store.recover_restore(committed) {
                tracing::error!(session = %id, %error, "恢复未完成的回退失败");
                return false;
            }
        }
        let mut viewed = match history.effective_messages() {
            Ok(viewed) => viewed,
            Err(error) => {
                tracing::error!(session = %id, %error, "装载会话：消息历史损坏");
                return false;
            }
        };
        // 崩溃恢复重投：读取消息记录、写消息、更新索引、销账在同一事务里完成。
        match history.claim_pending_queued_inputs(id) {
            Ok(messages) => viewed.extend(messages),
            Err(error) => {
                tracing::warn!(session = %id, %error, "装载会话：转正排队输入失败");
                return false;
            }
        }
        // 配置读不出来就不装载：拿 default 顶上会让工作目录变空、模型回默认，
        // 后续逻辑全当真。与同段其它 repo 失败一样——留痕后放弃这次装载
        let config = match self.deps.db.as_ref() {
            Some(db) => match crate::repo::agent_repo::read_config(db, &main_agent_id) {
                Ok(Some(config)) => config,
                Ok(None) => {
                    tracing::error!(session = %id, "装载会话：主 agent 配置缺失");
                    return false;
                }
                Err(error) => {
                    tracing::error!(session = %id, %error, "装载会话：读取主 agent 配置失败");
                    return false;
                }
            },
            None => crate::agent::config::AgentConfig::default(),
        };
        let (background_rows, agent_rows) = if let Some(db) = self.deps.db.as_ref() {
            let background_rows = match crate::repo::background_repo::list_by_session(db, id) {
                Ok(rows) => rows,
                Err(error) => {
                    tracing::error!(session = %id, %error, "装载会话：读取后台任务失败");
                    return false;
                }
            };
            let agent_rows = match crate::repo::agent_repo::list_by_session(db, id) {
                Ok(rows) => rows,
                Err(error) => {
                    tracing::error!(session = %id, %error, "装载会话：读取子 agent 登记失败");
                    return false;
                }
            };
            (background_rows, agent_rows)
        } else {
            (Vec::new(), Vec::new())
        };
        let folder = stored_folder.unwrap_or_else(|| Session::derive_folder(&config));
        // 认领放在最后一步：前面任何一步失败时停泊的通道原地没动，订阅者不受影响
        let channels = self.unpark_channels(id);
        let channels = self.assemble_session(id.to_string(), config, folder, viewed, channels);
        let Some(session) = self.get_session(id) else {
            return false;
        };
        session.background.restore_history(&background_rows);
        session.restore_sub_agents(agent_rows, channels);
        // 会话回到了内存：名册可能与卸载前不一样（子 Agent 以休眠态恢复），
        // 推一次全量让还挂着的订阅者对齐
        session.signal_metadata();
        tracing::info!("会话 {id} 惰性装载完成");
        true
    }

    /// 认领停泊的通道；没有（第一次装载，或停泊流已经被回收）就当新会话建。
    /// 幂等：两种来源对调用方没有差别
    fn unpark_channels(&self, id: &str) -> SessionChannels {
        self.parked
            .remove(id)
            .map(|(_, channels)| channels)
            .unwrap_or_else(|| SessionChannels::fresh(self.new_main_stream(id)))
    }

    /// 参与某个 id 的会话门。users 在持有 DashMap entry 时递增，与
    /// SessionTicket::drop 的 remove_if 共用分片锁，避免“旧门已摘、新门
    /// 已创建但旧等待者仍在跑”的重复装载窗口。
    fn begin_session_gate(&self, id: &str) -> SessionTicket {
        let gate = {
            let entry = self
                .session_gates
                .entry(id.to_string())
                .or_insert_with(|| Arc::new(SessionGate::new()));
            entry
                .users
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.gates_active
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            Arc::clone(entry.value())
        };
        SessionTicket {
            gates: self.session_gates.clone(),
            active: self.gates_active.clone(),
            id: id.to_string(),
            gate,
        }
    }

    /// 取会话对象（Arc 共享；调用方跨 await 持有安全）
    pub fn get_session(&self, id: &str) -> Option<Arc<Session>> {
        self.catalog.get(id)
    }

    /// daemon 能否退休：有装载中的门、或有会话仍被读、或有会话不能卸载，
    /// 都必须保持在线。判据只此一处
    pub async fn can_retire(&self) -> bool {
        if self.gates_active.load(std::sync::atomic::Ordering::Acquire) > 0 {
            return false;
        }
        let sessions = self.catalog.list();
        for session in sessions {
            if session.has_readers() {
                return false;
            }
            if !session.can_unload().await {
                return false;
            }
        }
        true
    }

    /// daemon 退休前调用：为每个仍在跑后台任务的会话落一条中断说明。
    /// 退休即进程退出，任务监视随之消失。
    /// 不写这条，模型下一轮只会看到 interrupted 状态位，却不知道任务为什么没了。
    /// 返回写入的任务总数。
    pub fn note_interrupted_tasks(&self) -> usize {
        self.catalog
            .list()
            .iter()
            .map(|session| session.note_tasks_interrupted_by_retirement())
            .sum()
    }

    /// daemon.activity 的第一半：有活在跑的会话数（在途 Run，或名下有跑着的任务）。
    /// 桌面端退出时据此决定能不能把 daemon 一起收掉——收掉就等于掐掉这些工作
    pub fn running_sessions(&self) -> usize {
        self.catalog
            .list()
            .iter()
            .filter(|session| session.is_running())
            .count()
    }

    /// daemon.activity 的第二半：在跑的后台任务数（后台命令、长时间工具）
    pub fn running_tasks(&self) -> usize {
        self.catalog
            .list()
            .iter()
            .map(|session| session.running_tasks())
            .sum()
    }

    /// 闲置回收一轮：闲置满 idle、且此刻可以卸载的会话全部换出内存，返回换出的
    /// 个数。顺手回收没人订阅的停泊通道。由维护循环调用（watchers）
    ///
    /// 门外先粗筛，进门再复查一遍：收集句柄到拿到门之间，这个会话可能刚被人
    /// 碰过、被别的路径卸掉或销毁。「可以卸载」（没有 Run、没有排队输入、没有
    /// 在途的写入与没到点的提醒）由卸载自己在写租约下判，这里不重复
    pub async fn unload_idle_sessions(&self, idle: Duration) -> usize {
        let mut unloaded = 0;
        for session in self.catalog.list() {
            if !session.is_idle_for(idle).await {
                continue;
            }
            let ticket = self.begin_session_gate(&session.id);
            let _gate = ticket.lock().await;
            let still_resident = self
                .get_session(&session.id)
                .is_some_and(|current| Arc::ptr_eq(&current, &session));
            if !still_resident || !session.is_idle_for(idle).await || !self.has_parking_slot() {
                continue;
            }
            if self.unload_loaded_session(session.clone()).await {
                tracing::info!(
                    session = %session.id,
                    "会话闲置卸载：runtime 已释放、通道停泊，下次访问时从库重建"
                );
                unloaded += 1;
            }
        }
        self.prune_parked_channels();
        unloaded
    }

    /// 停泊表还有没有位置（满了就不卸载，见 PARKED_CHANNELS_LIMIT）
    fn has_parking_slot(&self) -> bool {
        self.parked.len() < PARKED_CHANNELS_LIMIT
    }

    /// 回收没人看的停泊通道：停泊只为还挂着的订阅者存在，接收端没了它就没有
    /// 存在的理由
    fn prune_parked_channels(&self) {
        self.parked.retain(|_, channels| channels.has_subscribers());
    }

    /// 销毁会话：热会话先关闭入口、取消执行，并等待真实 Run 任务释放读租约；
    /// 取得生命周期写租约后才提交“删 DB + 删内存 + 删数据目录”。冷会话没有
    /// 运行期对象可等待，直接在同一会话门内删除持久事实。
    /// 子 agent 的对话记录（agent_messages 里键 = agent_id 的行）一并删——
    /// 它们只被成员表引用，会话亡了就是无主数据。
    pub async fn destroy_session(&self, id: &str) -> bool {
        let ticket = self.begin_session_gate(id);
        let _gate = ticket.lock().await;
        match self.get_session(id) {
            Some(session) => self.destroy_loaded_session(session).await,
            None => self.destroy_persistent_session(id),
        }
    }

    async fn destroy_loaded_session(&self, session: Arc<Session>) -> bool {
        let id = session.id.clone();
        // 已经进入关闭流程的会话也照样往下销毁：并发的销毁已被会话门排掉，
        // 这里要的是把持久事实删干净，不是抢「谁先关」
        let _ = session.begin_closing();
        let mut agent_ids = session.member_ids();
        session.shutdown().await;
        // 任务登记行由 Session 资源一起释放。
        if let Some(db) = self.deps.db.as_ref() {
            match crate::repo::agent_repo::list_by_session(db, &id) {
                Ok(rows) => agent_ids.extend(rows.into_iter().map(|row| row.id)),
                Err(error) => {
                    tracing::error!(session = %id, %error, "会话销毁：读取子 agent 登记失败");
                    return false;
                }
            }
        }
        agent_ids.sort();
        agent_ids.dedup();

        let mut facts_deleted = true;
        if let Some(db) = self.deps.db.as_ref()
            && let Err(error) = crate::repo::session_repo::delete_session_facts(db, &id, &agent_ids)
        {
            tracing::error!(session = %id, %error, "会话事实删除失败，内存实例仍会摘除");
            facts_deleted = false;
        }
        // 删除失败也要摘除内存实例：此时它已 closing、令牌已取消、后台已 shutdown，
        // 留在表里就是僵尸（装载被拒、投递无门，用户只能反复点销毁）。摘掉之后
        // 重试销毁会走冷路径 destroy_persistent_session，把残留事实再删一次
        let removed = self
            .catalog
            .remove_if(&id, |_, current| std::sync::Arc::ptr_eq(current, &session))
            .is_some();
        // 会话从此不存在：停泊的通道一并撤掉，订阅者收到通道关闭
        self.parked.remove(&id);
        // 事实没删干净时保留数据目录：消息与工具产物还在引用它
        if removed && facts_deleted {
            remove_session_data_dir(&self.deps.sessions_root, &id);
        }
        removed && facts_deleted
    }

    /// 冷会话销毁：没有 runtime / 任务表可取消，但事件流、agent_inputs、
    /// agents、background_tasks 与 sessions 索引仍是持久事实，必须原子删除。
    fn destroy_persistent_session(&self, id: &str) -> bool {
        let Some(db) = self.deps.db.as_ref() else {
            return false;
        };
        let main_agent_id = main_agent_key(id);
        let rows = match crate::repo::agent_repo::list_by_session(db, id) {
            Ok(rows) => rows,
            Err(error) => {
                tracing::error!(session = %id, %error, "冷会话销毁：读取子 agent 登记失败");
                return false;
            }
        };
        let has_agents = !rows.is_empty();
        let has_background = match crate::repo::background_repo::list_by_session(db, id) {
            Ok(rows) => !rows.is_empty(),
            Err(error) => {
                tracing::error!(session = %id, %error, "冷会话销毁：读取后台任务失败");
                return false;
            }
        };
        let mut agent_ids: Vec<String> = rows.into_iter().map(|row| row.id).collect();
        agent_ids.push(main_agent_id.clone());
        agent_ids.sort();
        agent_ids.dedup();
        let indexed = match crate::repo::session_repo::exists(db, id) {
            Ok(indexed) => indexed,
            Err(error) => {
                tracing::error!(session = %id, %error, "冷会话销毁：读取索引失败");
                return false;
            }
        };
        let has_main = crate::repo::agent_repo::exists(db, &main_agent_id);
        let has_messages = match crate::repo::session_repo::has_messages(db, &main_agent_id) {
            Ok(has_messages) => has_messages,
            Err(error) => {
                tracing::error!(session = %id, %error, "冷会话销毁：读取消息存在性失败");
                return false;
            }
        };
        if !indexed && !has_main && !has_messages && !has_agents && !has_background {
            return false;
        }
        if let Err(error) = crate::repo::session_repo::delete_session_facts(db, id, &agent_ids) {
            tracing::error!(session = %id, %error, "冷会话事实删除失败");
            return false;
        }
        // 会话从此不存在：停泊的通道一并撤掉，订阅者收到通道关闭
        self.parked.remove(id);
        remove_session_data_dir(&self.deps.sessions_root, id);
        true
    }

    /// 冷卸载：只把 Session 移出内存，消息历史、成员登记和任务事实保留在持久层；
    /// 事件流与元数据通道停泊到会话表名下，订阅不断。
    /// 有活跃 Run、排队输入、等待确认、运行中的后台任务或没到点的提醒时拒绝卸载。
    pub async fn unload_session(&self, id: &str) -> bool {
        let ticket = self.begin_session_gate(id);
        let _gate = ticket.lock().await;
        let Some(session) = self.get_session(id) else {
            return false;
        };
        self.unload_loaded_session(session).await
    }

    /// 卸载的事务体（调用方持有会话门）：关门 → 排干在途读者 → 收摊后台 →
    /// 摘出会话表 → 通道停泊。显式卸载与闲置卸载共用，差别只在进门之前的判据
    async fn unload_loaded_session(&self, session: Arc<Session>) -> bool {
        let id = session.id.clone();
        let Some(closing) = session.try_close().await else {
            return false;
        };
        // 写锁只用来「排干在途读者」：拿到它即已达标，closing 标志本身
        // 会挡住后来者（work_lease 取锁后会二次检查该标志）。
        // 继续持锁去 await shutdown() 会让之后每个读者永久排不上队。
        // 通知循环正是这样被饿死，表现是任务完成不再有人被叫醒，而运行中的一轮照常
        drop(closing);
        // 会话在内存里的东西全部收摊。还挂着的后台维护（在途的后台压缩）随之
        // 取消：不取消的话它攥着旧的上下文管理器跑到超时，为一个没人要的
        // 结果继续花 token
        session.session_cancel.cancel();
        session.background.shutdown().await;
        let channels = session.channels().await;
        let Some((_, removed_session)) = self
            .catalog
            .remove_if(&id, |_, current| Arc::ptr_eq(current, &session))
        else {
            session.reopen();
            return false;
        };
        self.parked.insert(id, channels);
        removed_session.stop_task_notifications();
        drop(removed_session);
        true
    }

    /// 等这个会话正在进行的生命周期事务（装载 / 卸载 / 销毁）在门里收尾。
    /// 命令入口撞上一个正在关闭的会话时用它：等卸载做完，再从库重建一份接活
    pub(crate) async fn wait_for_session_gate(&self, id: &str) {
        let ticket = self.begin_session_gate(id);
        drop(ticket.lock().await);
    }

    // ─── 信息查询（DB 索引行）────────────────────────────────

    /// 会话摘要列表（DB 索引行；folder 过滤：None=全部）
    pub fn list_session_summaries(
        &self,
        folder: Option<&str>,
    ) -> Result<Vec<SessionSummary>, String> {
        let Some(db) = self.deps.db.as_ref() else {
            return Ok(Vec::new());
        };
        crate::repo::session_repo::list_session_summaries(db, folder)
            .map_err(|error| format!("读取会话列表失败：{error}"))
    }

    // ─── 全局操作 ────────────────────────────────────────────

    /// 热重载：目录与钩子先全部重建，任一步失败全部保留旧态；全成才换句柄——
    /// 目录快照、产品设置、钩子三份一起换，读的一方不会拿到「新目录配旧钩子」
    /// 的组合超过一拍。生效语义：下一轮执行（正在跑的不中断）。配置文件的
    /// 读取是 daemon 的职责。经 SessionDeps 的共享句柄替换——全部 Session 立即可见
    pub fn reload(
        &self,
        model: &ModelSettings,
        settings: &SessionSettings,
    ) -> Result<ReloadSummary, String> {
        let fresh = CatalogSnapshot::build(model)?;
        let summary = ReloadSummary {
            model: model.model.clone(),
            default_provider: fresh
                .catalog
                .default_entry()
                .map(|e| e.info.id.clone())
                .unwrap_or_default(),
            provider_count: fresh.catalog.provider_count(),
            max_tokens: model.max_tokens,
        };
        let hooks = Arc::new(wem_agent_core::agent::hook::HookEngine::new(
            settings.hooks.clone().into_iter().map(Into::into).collect(),
        ));
        // 提交阶段：构建全成之后才换句柄。目录与设置各自整份原子；钩子句柄最后换：
        // 中间读到的最多是「新目录配旧钩子」，钩子只会晚一拍生效，不会拿着新钩子配旧模型
        replace_catalog(&self.deps.catalog, fresh);
        replace_settings(&self.deps.settings, settings.clone());
        self.deps.hooks.replace(hooks);
        Ok(summary)
    }

    pub fn list_models(&self) -> Vec<String> {
        load_catalog(&self.deps.catalog).catalog.list_models()
    }

    /// 当前这一版的选择串（`[agent].model` 的形状：`<端点或路由>/<模型>`）；
    /// 没配选择就回第一条已注册模型的名字
    pub fn model_selection(&self) -> String {
        let current = load_catalog(&self.deps.catalog);
        match current.catalog.default_selection() {
            Some(selection) => {
                let head = match &selection.path {
                    crate::agent::catalog::ModelSelectionPath::Route(name) => name,
                    crate::agent::catalog::ModelSelectionPath::Endpoint(id) => id,
                };
                format!("{head}/{}", selection.model)
            }
            None => current
                .catalog
                .default_entry()
                .map(|entry| entry.model().to_string())
                .unwrap_or_default(),
        }
    }

    pub fn stats(&self) -> crate::agent::stats::StatsSnapshot {
        self.deps.stats.snapshot()
    }
}

/// 删除会话的数据目录（快照、上传、工具大结果都在这里）。
/// id 只允许是单一路径分量，根目录本身永不删除。
fn remove_session_data_dir(sessions_root: &Path, id: &str) {
    let name = std::path::Path::new(id);
    if id == "." || id == ".." || name.components().count() != 1 {
        tracing::warn!("拒绝删除非法会话数据目录: {id}");
        return;
    }
    let dir = sessions_root.join(id);
    if dir == sessions_root || !dir.starts_with(sessions_root) {
        tracing::warn!("拒绝删除越界会话数据目录: {}", dir.display());
        return;
    }
    if let Err(e) = std::fs::remove_dir_all(&dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("删除会话数据目录失败（{}）: {e}", dir.display());
    }
}

// Tests

#[cfg(test)]
mod tests {
    use super::*;

    /// 全局助手创建分流：folder 归 NULL、锚点强制 ~/.wem/workspace（目录落盘）；
    /// 文件夹会话维持 folder 派生不变
    #[tokio::test]
    async fn global_session_branches_folder_and_anchor() {
        let data_root = tempfile::tempdir().unwrap();
        let assistant_dir = data_root.path().join("assistant");
        let mgr = SessionRegistry::new(data_root.path(), &assistant_dir);

        // 助手：请求方 even 带了 working_dir 也被忽略（锚点由 daemon 统一决定）
        let id = mgr
            .create_session(AgentConfig {
                is_global: true,
                working_dir: std::path::PathBuf::from("C:/somewhere/else"),
                ..Default::default()
            })
            .expect("create session");

        let config = mgr
            .get_session(&id)
            .unwrap()
            .config_of(&crate::repo::agent_repo::main_agent_key(&id))
            .expect("主 agent 配置在表里");
        assert!(config.is_global);
        assert_eq!(config.working_dir, assistant_dir);
        // 锚点目录确实落盘
        assert!(assistant_dir.is_dir());

        // 对照：文件夹会话 working_dir 正常保留
        let proj = mgr
            .create_session(AgentConfig {
                working_dir: std::path::PathBuf::from("."),
                ..Default::default()
            })
            .expect("create folder session");
        let proj_config = mgr
            .get_session(&proj)
            .unwrap()
            .config_of(&crate::repo::agent_repo::main_agent_key(&proj))
            .expect("主 agent 配置在表里");
        assert!(!proj_config.working_dir.as_os_str().is_empty());
    }

    #[tokio::test]
    async fn session_keeps_tool_policy_without_materializing_the_registry() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let expected = vec!["read_file".to_string(), "not_installed_yet".to_string()];
        let id = mgr
            .create_session(AgentConfig {
                allowed_tools: expected.clone(),
                ..Default::default()
            })
            .expect("create session");

        let config = mgr
            .get_session(&id)
            .unwrap()
            .config_of(&crate::repo::agent_repo::main_agent_key(&id))
            .expect("主 agent 配置在表里");
        assert_eq!(config.allowed_tools, expected);
    }

    #[test]
    fn agent_communication_tools_are_role_directional() {
        use crate::agent::tools::ToolSurface;
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let main_names = crate::agent::sessions::tool_surface::SessionToolSurface::new(
            Default::default(),
            crate::agent::AgentKind::Main,
        )
        .names(&[], &mgr.deps.tools);
        let main = crate::agent::tools::AgentToolSet::resolve(&mgr.deps.tools, &main_names, "", 0);
        assert!(main.contains("send_to_sub_agent"));
        assert!(!main.contains("send_to_main"));
        assert!(main.contains("release_agent"));
        assert!(main.contains("stop_sub_agent"));
        for name in [
            "fork_current",
            "release_agent",
            "send_to_main",
            "send_to_sub_agent",
            "stop_sub_agent",
            "spawn_agent",
        ] {
            assert!(mgr.deps.tools.get(name).is_some(), "{name} 应注册");
            assert!(
                mgr.deps
                    .tools
                    .get(name)
                    .is_some_and(|entry| entry.source.is_none()),
                "{name} 应是运行时协议操作，不属于任何来源"
            );
        }
        assert!(
            !mgr.deps
                .tools
                .source_ids()
                .iter()
                .any(|source_id| source_id.as_str().starts_with("runtime:"))
        );

        let sub_names = crate::agent::sessions::tool_surface::SessionToolSurface::new(
            Default::default(),
            crate::agent::AgentKind::Sub,
        )
        .names(&[], &mgr.deps.tools);
        let sub =
            crate::agent::tools::AgentToolSet::resolve(&mgr.deps.tools, &sub_names, "sub-1", 0);
        assert!(sub.contains("send_to_main"));
        assert!(!sub.contains("send_to_sub_agent"));
        assert!(!sub.contains("release_agent"));
        assert!(
            !sub.contains("stop_sub_agent"),
            "打断别的 agent 是主 agent 的事：子 agent 只在自己的活里干活"
        );
    }

    /// 子 agent 继承的是一份改名前的旧白名单（会话配置持久化了当时的
    /// 工具集快照，里面写的是 file_read 一类旧名）。
    /// 求交前必须归一到规范名。
    /// 否则旧名被字面剔除，子 agent 丢掉读文件工具。
    /// 实测八个子 agent 里五个报「没有 read_file」的根因就在这里。
    /// 回传通道不受白名单裁剪，在真实装配下同样要在。
    #[test]
    fn sub_agent_with_stale_allowlist_keeps_core_tools() {
        use crate::agent::tools::ToolSurface;
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let stale = vec!["file_read".to_string(), "file_write".to_string()];
        let names = crate::agent::sessions::tool_surface::SessionToolSurface::new(
            Default::default(),
            crate::agent::AgentKind::Sub,
        )
        .names(&stale, &mgr.deps.tools);
        let set = crate::agent::tools::AgentToolSet::resolve(&mgr.deps.tools, &names, "", 0);
        assert!(
            set.contains("read_file"),
            "旧名 file_read 应归一为 read_file"
        );
        assert!(
            set.contains("write_file"),
            "旧名 file_write 应归一为 write_file"
        );
        assert!(set.contains("send_to_main"), "回传通道始终在");
    }

    #[tokio::test]
    async fn agent_events_are_isolated_by_explicit_subscription() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let a = mgr
            .create_session(AgentConfig::default())
            .expect("create session a");
        let b = mgr
            .create_session(AgentConfig::default())
            .expect("create session b");
        let mut events_a = mgr.get_event_sender(&a).unwrap().subscribe();
        let mut events_b = mgr.get_event_sender(&b).unwrap().subscribe();

        mgr.get_session(&a).unwrap().event_sender().send(
            crate::agent::events::AgentUpdate::RunSettled {
                outcome: crate::agent::runtime::RunOutcome::Completed,
            },
        );
        mgr.get_session(&b)
            .unwrap()
            .event_sender()
            .send(crate::agent::events::AgentUpdate::TextDelta { text: "x".into() });

        let event_a = events_a.recv().await.unwrap();
        let event_b = events_b.recv().await.unwrap();
        assert_eq!(event_a.scope_id, a);
        assert_eq!(event_b.scope_id, b);
        assert_eq!(event_a.agent_id, "main");
        assert_eq!(event_b.agent_id, "main");
    }

    /// daemon 退休前的交代：仍在跑的后台任务要留下「被中断」的历史说明。
    /// 否则下一轮模型只看到 interrupted 状态位，不知道任务为什么没有结果
    #[tokio::test]
    async fn retirement_notes_interrupted_tasks() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let id = mgr
            .create_session(AgentConfig::default())
            .expect("create session");
        let session = mgr.get_session(&id).unwrap();
        let _guard =
            session
                .tasks
                .clone()
                .spawn(wem_agent_core::agent::background::BackgroundSpawn {
                    agent_id: "main".into(),
                    kind: wem_agent_core::agent::background::BackgroundKind::background_command(),
                    summary: "cargo test".into(),
                    output: None,
                    stop: None,
                    deadline: None,
                });

        assert_eq!(
            mgr.note_interrupted_tasks(),
            1,
            "一个进行中任务应写一条说明"
        );
    }

    #[tokio::test]
    async fn destroy_removes_session_data_dir() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let id = mgr
            .create_session(AgentConfig::default())
            .expect("create session");
        let dir = mgr.deps.sessions_root.join(&id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("probe"), b"x").unwrap();

        assert!(mgr.destroy_session(&id).await);
        assert!(!dir.exists(), "会话销毁后数据目录应被删除");
    }

    #[tokio::test]
    async fn unload_session_requires_idle() {
        use crate::agent::runtime::AgentRunState;

        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let id = mgr
            .create_session(AgentConfig::default())
            .expect("create session");
        let runtime = mgr.get_session(&id).unwrap().runtime();
        runtime.lock().await.set_state(AgentRunState::Running);
        assert!(!mgr.unload_session(&id).await);

        runtime.lock().await.set_state(AgentRunState::Idle);
        assert!(mgr.unload_session(&id).await);
        assert!(mgr.get_session(&id).is_none());
    }

    #[tokio::test]
    async fn unload_then_load_restores_persisted_session() {
        let (mgr, _data_root) = registry_with_db();
        let id = mgr
            .create_session(AgentConfig::default())
            .expect("create session");

        assert!(mgr.unload_session(&id).await);
        assert!(mgr.load_session(&id).await);
        assert!(mgr.session_snapshot(&id).await.is_ok());
    }

    fn registry_with_db() -> (SessionRegistry, tempfile::TempDir) {
        crate::tests::registry_with_db(SessionSettings::default())
    }

    /// 卸载不断订阅：卸载前挂上的接收端，在会话换出内存、再从库重建之后照常
    /// 收事件——同一个纪元、序号接着走，断线补发还补得到卸载前的那一条
    #[tokio::test]
    async fn unloading_parks_the_channels_and_a_reload_continues_the_same_stream() {
        let (mgr, _data_root) = registry_with_db();
        let id = mgr
            .create_session(AgentConfig::default())
            .expect("create session");
        let mut events = mgr
            .subscribe_agent_events(&id, "main")
            .await
            .expect("main events");
        let mut metadata = mgr.subscribe_session_metadata(&id).await.expect("metadata");
        let epoch = mgr.get_event_sender(&id).unwrap().epoch().to_string();
        mgr.get_event_sender(&id)
            .unwrap()
            .send(crate::agent::events::AgentUpdate::TextDelta {
                text: "卸载前".into(),
            });
        assert_eq!(events.recv().await.expect("event channel open").seq, 1);

        assert!(mgr.unload_session(&id).await);
        assert!(mgr.get_session(&id).is_none(), "会话表不再持有它的 runtime");

        assert!(mgr.load_session(&id).await);
        let stream = mgr.get_event_sender(&id).unwrap();
        assert_eq!(stream.epoch(), epoch, "重建认领停泊的通道：纪元不变");
        assert_eq!(stream.last_seq(), 1, "序号从停泊时接着走");
        assert!(
            metadata.try_recv().is_ok(),
            "会话回到内存：推一次全量名册，让还挂着的订阅者对齐"
        );

        stream.send(crate::agent::events::AgentUpdate::TextDelta {
            text: "卸载后".into(),
        });
        let after = events.recv().await.expect("卸载前挂上的接收端仍然收得到");
        assert_eq!((after.epoch.as_str(), after.seq), (epoch.as_str(), 2));
        let replayed = mgr
            .replay_agent_events(&id, "main", &epoch, 0)
            .await
            .expect("同一个纪元，卸载前的那一条补得回来");
        assert_eq!(
            replayed.iter().map(|event| event.seq).collect::<Vec<_>>(),
            [1, 2]
        );
    }

    /// 闲置回收的闸门：有 Run 在跑的、闲置未满的、还等着定时提醒的都不卸；
    /// 三样都不占的才换出内存
    #[tokio::test]
    async fn idle_unload_takes_only_sessions_that_are_idle_and_free() {
        use crate::agent::runtime::AgentRunState;
        use crate::agent::sessions::notice_bus::Notice;
        use std::time::Duration;

        let (mgr, _data_root) = registry_with_db();
        let id = mgr
            .create_session(AgentConfig::default())
            .expect("create session");
        let runtime = mgr.get_session(&id).unwrap().runtime();
        let idle = Duration::ZERO;

        runtime.lock().await.set_state(AgentRunState::Running);
        assert_eq!(mgr.unload_idle_sessions(idle).await, 0, "有 Run 在跑");

        runtime.lock().await.set_state(AgentRunState::Idle);
        assert_eq!(
            mgr.unload_idle_sessions(Duration::from_secs(3600)).await,
            0,
            "闲置未满"
        );
        assert!(mgr.get_session(&id).is_some());

        let session = mgr.get_session(&id).unwrap();
        session.inbox.notify_after(
            Duration::from_secs(3600),
            Notice::timer(None, "回来看构建".into()),
            session.session_cancel.clone(),
        );
        assert_eq!(mgr.unload_idle_sessions(idle).await, 0, "有提醒还没到点");
        assert!(
            !mgr.unload_session(&id).await,
            "显式卸载同样不放行：换了内存，这个提醒就没了"
        );

        // 测试里直接撤销提醒（正式路径是到点投递或销毁），等它退出登记
        session.session_cancel.cancel();
        for _ in 0..100 {
            if !session.inbox.has_pending_notices() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert_eq!(mgr.unload_idle_sessions(idle).await, 1);
        assert!(mgr.get_session(&id).is_none());
    }

    /// 停泊表有上限：满了之后闲置的会话照常驻留，不挤掉别人的通道——
    /// 被挤掉的订阅者会静默失联
    #[tokio::test]
    async fn a_full_parking_table_stops_unloading_instead_of_evicting_subscribers() {
        use std::time::Duration;

        let (mgr, _data_root) = registry_with_db();
        let mut watchers = Vec::new();
        let mut ids = Vec::new();
        for _ in 0..=PARKED_CHANNELS_LIMIT {
            let id = mgr
                .create_session(AgentConfig::default())
                .expect("create session");
            watchers.push(mgr.subscribe_session_metadata(&id).await.expect("metadata"));
            ids.push(id);
        }

        assert_eq!(
            mgr.unload_idle_sessions(Duration::ZERO).await,
            PARKED_CHANNELS_LIMIT
        );
        let resident: Vec<&String> = ids
            .iter()
            .filter(|id| mgr.get_session(id).is_some())
            .collect();
        assert_eq!(resident.len(), 1, "超出上限的那一个留在内存里");
        assert_eq!(mgr.parked.len(), PARKED_CHANNELS_LIMIT);
        assert!(
            mgr.parked.iter().all(|entry| entry.has_subscribers()),
            "先到的订阅者一个都没被挤掉"
        );
    }

    /// 销毁一个已卸载的会话：停泊的通道一并撤掉，订阅者收到的是通道关闭
    #[tokio::test]
    async fn destroying_an_unloaded_session_closes_its_parked_channels() {
        let (mgr, _data_root) = registry_with_db();
        let id = mgr
            .create_session(AgentConfig::default())
            .expect("create session");
        let mut events = mgr
            .subscribe_agent_events(&id, "main")
            .await
            .expect("main events");
        assert!(mgr.unload_session(&id).await);
        assert!(mgr.parked.contains_key(&id));

        assert!(mgr.destroy_session(&id).await);
        assert!(mgr.parked.is_empty());
        assert!(matches!(
            events.recv().await,
            Err(tokio::sync::broadcast::error::RecvError::Closed)
        ));
    }

    /// 停泊只为还挂着的订阅者存在：最后一个接收端没了，下一轮回收就把通道清掉；
    /// 之后再装载就当第一次建（新的纪元），不报错
    #[tokio::test]
    async fn parked_channels_are_reclaimed_once_nobody_is_watching() {
        use std::time::Duration;

        let (mgr, _data_root) = registry_with_db();
        let id = mgr
            .create_session(AgentConfig::default())
            .expect("create session");
        let events = mgr
            .subscribe_agent_events(&id, "main")
            .await
            .expect("main events");
        let epoch = mgr.get_event_sender(&id).unwrap().epoch().to_string();
        assert!(mgr.unload_session(&id).await);

        assert_eq!(mgr.unload_idle_sessions(Duration::ZERO).await, 0);
        assert!(mgr.parked.contains_key(&id), "还有订阅者：留着");

        drop(events);
        assert_eq!(mgr.unload_idle_sessions(Duration::ZERO).await, 0);
        assert!(!mgr.parked.contains_key(&id), "没人看了：回收");

        assert!(mgr.load_session(&id).await);
        assert_ne!(
            mgr.get_event_sender(&id).unwrap().epoch(),
            epoch,
            "停泊流没了就新建：认领是幂等的"
        );
    }

    /// 配置读不出来就拒绝装载（fail-closed）：行缺失与坏 JSON 两条路径都不得
    /// 用 `AgentConfig::default()` 顶上，也不得留下半个会话
    #[tokio::test]
    async fn loading_refuses_when_agent_config_is_broken_or_missing()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::Builder::new()
            .prefix("wem-config-broken-")
            .tempdir()
            .expect("系统临时目录不可用");
        let path = dir.path().join("wem.db");
        let db = crate::repo::init_db(&path.to_string_lossy())?;
        let mgr = SessionRegistry::with_db(
            db,
            CatalogSnapshot::default(),
            SessionSettings::default(),
            crate::agent::tools::ToolRegistry::new(),
            dir.path(),
            &dir.path().join("assistant"),
        );
        let id = mgr
            .create_session(AgentConfig::default())
            .expect("create session");
        assert!(
            mgr.unload_session(&id).await,
            "先卸载，让下次 load 真去读库"
        );
        let key = crate::repo::agent_repo::main_agent_key(&id);

        // 坏 JSON：读配置出错 → 拒绝装载
        {
            let conn = rusqlite::Connection::open(&path)?;
            conn.execute(
                "UPDATE agents SET config = '{ broken' WHERE id = ?1",
                [&key],
            )?;
        }
        assert!(
            !mgr.load_session(&id).await,
            "读配置出错必须拒绝装载，而不是拿默认值顶上"
        );
        assert!(mgr.get_session(&id).is_none(), "失败后不得留下会话");

        // 行缺失：同样拒绝
        {
            let conn = rusqlite::Connection::open(&path)?;
            conn.execute("DELETE FROM agents WHERE id = ?1", [&key])?;
        }
        assert!(!mgr.load_session(&id).await, "配置行缺失同样拒绝装载");
        assert!(mgr.get_session(&id).is_none(), "失败后不得留下会话");
        Ok(())
    }

    // ─── 文件系统只读视图（fs.list / fs.read）───────────────────

    /// 一个工作目录在临时目录里的会话
    fn session_in(dir: &std::path::Path) -> (SessionRegistry, String, tempfile::TempDir) {
        let (mgr, data_root) = registry_with_db();
        let id = mgr
            .create_session(AgentConfig {
                working_dir: dir.to_path_buf(),
                ..Default::default()
            })
            .expect("create session");
        (mgr, id, data_root)
    }

    /// 越界一律拒：`..` 与工作目录之外的绝对路径都进不去（与 read_file 同一条边界）
    #[tokio::test]
    async fn fs_paths_outside_the_working_dir_are_refused() {
        use crate::agent::sessions::FileReadError;

        let dir = tempfile::tempdir().unwrap();
        let (mgr, id, _data_root) = session_in(dir.path());
        std::fs::write(dir.path().join("inside.txt"), "hi").unwrap();
        let outside = dir.path().parent().unwrap().join("wem-fs-outside.txt");
        std::fs::write(&outside, "nope").unwrap();

        for path in ["../wem-fs-outside.txt", outside.to_str().unwrap()] {
            let error = mgr.fs_read(&id, path).await.expect_err("越界必须拒");
            assert!(
                matches!(error, FileReadError::Denied(_)),
                "{path} 应被边界拒: {error}"
            );
        }
        // 工作目录内的相对路径照常
        assert_eq!(mgr.fs_read(&id, "inside.txt").await.unwrap().content, "hi");
        let _ = std::fs::remove_file(&outside);
    }

    /// 大目录分页：按名字稳定排序，翻页不漏也不重；隐藏文件照样列出来
    #[tokio::test]
    async fn fs_list_pages_a_large_directory_without_gaps_or_repeats() {
        let dir = tempfile::tempdir().unwrap();
        let (mgr, id, _data_root) = session_in(dir.path());
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join(".hidden"), "x").unwrap();
        for index in 0..120 {
            std::fs::write(dir.path().join(format!("f{index:04}.txt")), "x").unwrap();
        }

        // 每页 50 条，翻到没有更多为止
        let mut seen: Vec<String> = Vec::new();
        let mut offset = 0usize;
        loop {
            let page = mgr
                .fs_list(&id, "", offset, Some(50))
                .await
                .expect("列目录");
            assert!(page.entries.len() <= 50);
            seen.extend(page.entries.iter().map(|entry| entry.name.clone()));
            offset += page.entries.len();
            if !page.has_more {
                break;
            }
            assert!(!page.entries.is_empty(), "说还有更多就不能给空页");
        }

        // 121 个条目（120 个文件 + 一个隐藏文件）+ 1 个目录，一个不漏、一个不重
        assert_eq!(seen.len(), 122, "翻页把条目漏了或重复了: {seen:?}");
        let unique: std::collections::BTreeSet<&String> = seen.iter().collect();
        assert_eq!(unique.len(), 122);
        assert!(seen.iter().any(|name| name == ".hidden"));

        // 同一目录两次同一页顺序一致（分页稳定的前提）
        let first = mgr.fs_list(&id, "", 0, Some(20)).await.expect("第一页");
        let again = mgr.fs_list(&id, "", 0, Some(20)).await.expect("第一页");
        assert_eq!(first, again, "同一页两次调用必须一模一样");

        // 小目录一页给完，没有更多
        let small = mgr.fs_list(&id, "sub", 0, None).await.expect("列子目录");
        assert!(!small.has_more);
        assert!(small.entries.is_empty());
    }

    /// 目录一页的上限：客户端要一万条也只给一页，剩下的靠 has_more 继续拉
    #[tokio::test]
    async fn fs_list_caps_a_page_at_the_limit() {
        let dir = tempfile::tempdir().unwrap();
        let (mgr, id, _data_root) = session_in(dir.path());
        for index in 0..520 {
            std::fs::write(dir.path().join(format!("f{index:04}.txt")), "x").unwrap();
        }

        let listing = mgr.fs_list(&id, "", 0, Some(10_000)).await.expect("列目录");
        assert_eq!(listing.entries.len(), 500, "一页最多 500 条");
        assert!(listing.has_more, "520 个条目超过一页，必须说还有更多");
    }

    /// 大文件：正文只给一段，截断标记与真实总大小一起交出去（前端据此出「打开全部」）
    #[tokio::test]
    async fn fs_read_marks_truncation_and_reports_the_real_size() {
        let dir = tempfile::tempdir().unwrap();
        let (mgr, id, _data_root) = session_in(dir.path());

        // 行数超上限
        let body: String = (0..6000).map(|line| format!("line {line}\n")).collect();
        std::fs::write(dir.path().join("many_lines.txt"), &body).unwrap();
        let many = mgr.fs_read(&id, "many_lines.txt").await.expect("读文件");
        assert!(many.truncated, "行数超上限必须报截断");
        assert_eq!(many.size_bytes, body.len() as u64, "总大小报真实的那个");
        assert!(many.returned_bytes < many.size_bytes);
        assert!(many.content.starts_with("line 0\n"));
        assert!(!many.is_binary);

        // 字节超上限（单行、没有换行，行数上限管不到）
        let long = "x".repeat(300 * 1024);
        std::fs::write(dir.path().join("one_line.txt"), &long).unwrap();
        let wide = mgr.fs_read(&id, "one_line.txt").await.expect("读长行");
        assert!(wide.truncated, "字节超上限必须报截断");
        assert_eq!(wide.size_bytes, long.len() as u64);
        assert!(wide.returned_bytes < wide.size_bytes);

        // 小文件原样给全
        std::fs::write(dir.path().join("small.txt"), "hello\n").unwrap();
        let small = mgr.fs_read(&id, "small.txt").await.expect("读小文件");
        assert!(!small.truncated);
        assert_eq!(small.content, "hello\n");
        assert_eq!(small.returned_bytes, small.size_bytes);
    }

    /// 二进制：只给标记与大小，不回正文（不当文本硬塞一坨乱码）
    #[tokio::test]
    async fn fs_read_returns_a_marker_for_binary_files() {
        let dir = tempfile::tempdir().unwrap();
        let (mgr, id, _data_root) = session_in(dir.path());
        std::fs::write(dir.path().join("blob.bin"), [0u8, 159, 146, 150, 0, 1, 2]).unwrap();

        let file = mgr.fs_read(&id, "blob.bin").await.expect("读二进制");
        assert!(file.is_binary);
        assert!(file.content.is_empty(), "二进制不返回正文");
        assert_eq!(file.size_bytes, 7);
    }

    /// daemon.activity：在跑的会话与后台任务各算各的，落定之后归零
    #[tokio::test]
    async fn activity_counts_sessions_with_work_in_flight() {
        use wem_agent_core::agent::background::{BackgroundKind, BackgroundStatus, BackgroundTask};

        let dir = tempfile::tempdir().unwrap();
        let (mgr, id, _data_root) = session_in(dir.path());
        assert_eq!((mgr.running_sessions(), mgr.running_tasks()), (0, 0));

        let session = mgr.get_session(&id).expect("会话在内存里");
        session.tasks.register(BackgroundTask {
            id: "t1".into(),
            agent_id: "main".into(),
            kind: BackgroundKind::background_command(),
            summary: "sleep 60".into(),
            status: BackgroundStatus::Running,
            output: None,
            stop: None,
            started_at: "10:00".into(),
            updated_at: "10:00".into(),
        });
        assert_eq!(
            (mgr.running_sessions(), mgr.running_tasks()),
            (1, 1),
            "有任务在跑就计入"
        );

        assert!(
            session
                .tasks
                .settle("t1", BackgroundStatus::Done { exit: Some(0) })
        );
        assert_eq!(
            (mgr.running_sessions(), mgr.running_tasks()),
            (0, 0),
            "落定之后不再算在跑"
        );
    }
}
