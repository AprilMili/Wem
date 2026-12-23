//! SessionRegistry — 会话表 + 生命周期 + 装配点 + 全局资源与全局操作
//!
//! 一个概念，一个目录。这里放结构体、构造、创建与访问器；其余按变化方向各占一个文件：
//! - gate.rs：生命周期互斥门与参与票（load / unload / destroy 串行化）
//! - birth.rs：主 agent 的出生，create 与 load 共用的一条装配路径
//! - session_lifecycle.rs：惰性装载、闲置换出、显式卸载、销毁、停泊的会话通道、退休判定
//! - query.rs：摘要列表、配置热重载、模型名单、统计
//! - tests.rs：场景测试
//!
//! 单个会话自己的事 Session 答（session/）；RPC / 直连的会话级入口（装载 +
//! 错误翻译 + 落到 Session）在 session_commands.rs；工具回调路由在 control.rs。设计要点：
//! - 创建写入 agents 当前状态；列表索引行等首条用户消息才物化
//! - 冷启动：daemon 重启后不预装载任何会话；load_session 按需从消息历史派生
//! - 闲置：超过 idle_timeout 没人碰、又没有活没做完的会话，由维护循环换出内存；
//!   通道停泊在这里、订阅不断，下次有人来按需重建并认领
//! - 崩溃中断：一轮收尾会写 RunEnded，重启后没有收尾记录的 run 按中断处理

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;
use tokio::sync::Mutex;

use crate::agent::catalog::ModelSettings;
use crate::agent::catalog::snapshot::{
    CatalogSnapshot, load as load_catalog, replace as replace_catalog,
};
use crate::agent::config::AgentRecord;
use crate::agent::events::event_stream::AgentEventStream;
use crate::agent::prompt::DefaultPrompt;
use crate::agent::sessions::model_selector::AgentSettingsTable;
use crate::agent::sessions::settings::{
    SessionSettings, load as load_settings, replace as replace_settings,
};
use crate::repo::agent_repo::main_agent_key;

use super::channels::SessionChannels;
use super::control::SessionControl;
use super::session::Session;
use super::session_catalog::SessionCatalog;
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

mod birth;
mod gate;
mod query;
mod session_lifecycle;

#[cfg(test)]
mod tests;

use gate::{SessionGate, SessionTicket};

impl SessionRegistry {
    pub(crate) fn commands(&self) -> super::session_commands::SessionCommandService<'_> {
        super::session_commands::SessionCommandService::new(self)
    }

    /// 无 DB 构造（测试/内存）：默认目录与设置。data_root 是会话数据的落点，
    /// assistant_working_dir 是全局助手的工作区——两处都由调用方给，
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

    /// 无 DB 构造（测试/内存）：目录由调用方给，设置取默认。约定同 new
    pub fn with_catalog(
        catalog: CatalogSnapshot,
        data_root: &Path,
        assistant_working_dir: &Path,
    ) -> Self {
        Self::assemble(
            None,
            catalog,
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
        let control: Arc<SessionControl> = Arc::new(SessionControl(session_catalog.shared_map()));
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
        // 注册必须发生在 registry 被 Arc 共享之前；编辑工具持有的快照与
        // history_search 持有的查询源在这里交进去
        super::super::tools::builtin::register(
            &deps.tools,
            deps.history_query_source(),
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

    /// 新建会话：分配 id，并在 agents 表写 main 当前状态与登记行（会话级设置 +
    /// 出生事实）；列表索引行等首条用户消息才物化。
    /// 默认成员：user + 一个主 agent（按那份登记行出生）
    pub fn create_session(&self, record: AgentRecord) -> Result<String, String> {
        let id = uuid::Uuid::new_v4().to_string();
        // 全局助手：归属 NULL（不进文件夹列表），锚点强制 ~/.wem/workspace
        //（首次创建即落盘；请求方传的 working_dir 对助手无意义，忽略）
        let mut record = record;
        // 客户端可能把清单里的选择串（<端点>/<模型>）原样传来：落配置的是能唯一指到
        // 那个模型的最短写法（全目录只有一家声明这个模型时是裸模型名，多家声明同一
        // 模型时是 <端点>/<模型>）。空串不动——「跟随全局默认」是合法配置；解析不了
        // 的名字原样留着：会话出生不因模型拒（出生检查只留痕，名册显示、/model 改得了），
        // 下一轮由 resolve_turn 报出来
        if !record.settings.model.trim().is_empty() {
            let current = crate::agent::catalog::snapshot::load(&self.deps.catalog);
            if let Ok(entry) = current.catalog.resolve(&record.settings.model) {
                record.settings.model = current.catalog.model_reference(entry);
            }
        }
        if record.settings.is_global {
            let ws = self.assistant_working_dir.clone();
            std::fs::create_dir_all(&ws).map_err(|e| format!("创建全局助手工作目录失败：{e}"))?;
            record.birth.working_dir = ws;
        }
        // 主 agent 的名单是出生事实：允许名单跟着请求（None = 全部工具，新工具自动出现），
        // 拒绝名单恒有回传通道——它没有上级。产品规矩在出生点落定，随登记行持久化
        let return_channel = crate::agent::sessions::tool_allowlist::RETURN_CHANNEL.to_string();
        if !record.birth.denied_tools.contains(&return_channel) {
            record.birth.denied_tools.push(return_channel);
        }
        let main_agent_id = main_agent_key(&id);
        if let Some(db) = self.deps.db.as_ref() {
            crate::repo::agent_repo::insert_main(db, &main_agent_id, &id, &record)
                .map_err(|e| format!("保存主 Agent 登记行失败：{e}"))?;
        }
        let folder = Session::derive_folder(&record);
        self.assemble_session(
            id.clone(),
            record,
            folder,
            Vec::new(),
            SessionChannels::fresh(self.new_main_stream(&id)),
        )?;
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
}
