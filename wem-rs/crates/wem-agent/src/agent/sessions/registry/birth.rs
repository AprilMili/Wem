//! 主 agent 的出生：create 与 load 共用的一条装配路径，建 runtime、起事件转发、入表。

use wem_agent_core::agent::runtime::{Agent, AgentProfile, ComponentSet, UserContext};

use super::*;
use crate::agent::assembly::{birth_refusal, warn_findings};
use crate::agent::config::{AgentRecord, BirthRecord};
use crate::agent::sessions::birth_check::{BirthCheckInput, BirthKind, birth_check};

impl SessionRegistry {
    /// 装配会话（create/load 共用）：登记行（会话级设置 + 出生事实）+ 重放产物 →
    /// 出生检查 → 建 runtime + 起事件转发 + 入表。通道随传入的来：新会话是全新的纪元，
    /// 重建的会话认领停泊的那一份。交回的通道里还剩没被认领的子 Agent 流，
    /// 由调用方接着交给成员恢复。失败只有一种：出生检查有 Error——会话出生里能拦的
    /// 只有名单（拒绝名单里的回传通道不在注册表里——装配漏注册了它）；模型、工作目录、
    /// 凭据是留痕的 Warning，拒了就把用户锁在修复路径外（见 BirthKind::Session）
    pub(super) fn assemble_session(
        &self,
        id: String,
        record: AgentRecord,
        folder: Option<String>,
        viewed: Vec<crate::agent::message::AgentMessage>,
        channels: SessionChannels,
    ) -> Result<SessionChannels, String> {
        let AgentRecord { settings, birth } = record;
        let BirthRecord {
            working_dir,
            budget_tokens,
            system_prompt_override,
            allowed_tools,
            denied_tools,
        } = birth;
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
        // 逐 agent 的活设置表：本轮先写入主 agent 的那份，路由器与会话共享同一份
        let agent_settings = AgentSettingsTable::empty();
        agent_settings
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(main_agent_id.clone(), settings.clone());
        // 设置里记的可选来源开关推进注册表（开关按作用域记，这里带本会话的键）：
        // 出生时只做并集——本会话上次关掉的不因设置里还记着而打开，别的会话不受影响
        for source in &settings.enabled_sources {
            self.deps.tools.set_source_enabled(&id, source, true);
        }
        let product = load_settings(&self.deps.settings);
        let recorder = Arc::new(crate::agent::storage::SessionRecorder::new(
            self.deps.main_persist_fn(main_agent_id.clone(), id.clone()),
            self.deps
                .main_input_persist_fn(main_agent_id.clone(), id.clone()),
            self.deps.snapshots.clone(),
            id.clone(),
            crate::agent::sessions::MAIN_AGENT_ID.to_string(),
        ));
        // 主 agent 的组件：会话级共享的几样（工具箱、执行资源、统计、文案、钩子、产物存储）
        // 与本 agent 自己的几样（记录器、事件流、模型路由、权限引擎）
        let mut components = ComponentSet::new(
            Arc::new(crate::agent::sessions::model_selector::ConfigSelector::new(
                self.deps.catalog.clone(),
                agent_settings.clone(),
                main_agent_id.clone(),
            )),
            self.deps.context_factory(),
            self.deps.prompt.clone(),
        );
        components.tools = self.deps.tools.clone();
        components.execution = services.resources.clone();
        // 主 agent 出生：权限引擎由业务装配（全局 + 文件夹配置在这里加载）
        components.permission = Arc::new(Mutex::new(crate::agent::permission::engine_for(
            &working_dir,
        )));
        components.recorder = recorder;
        components.sink = Arc::new(event_tx.clone());
        components.stats = self.deps.stats.clone();
        components.hooks = self.deps.hooks.clone();
        components.artifacts = artifacts.clone();
        let catalog = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        let findings = birth_check(&BirthCheckInput {
            kind: BirthKind::Session,
            registry: &self.deps.tools,
            catalog: &catalog,
            allowed_tools: allowed_tools.as_deref(),
            denied_tools: &denied_tools,
            harness: None,
            settings: &settings,
            working_dir: &working_dir,
        });
        if let Some(error) = birth_refusal(&findings) {
            return Err(error);
        }
        // 主 agent 直接在出生点构造出生档案：名单是出生事实，出生检查只校验在册
        let main_agent = Agent::assemble(
            components,
            AgentProfile {
                id: crate::agent::sessions::MAIN_AGENT_ID.to_string(),
                agent_id: None,
                scope_id: id.clone(),
                working_dir: working_dir.clone(),
                budget_tokens,
                context_max_tokens: product
                    .context_limits
                    .max_tokens_for(crate::agent::AgentKind::Main),
                allowed_tools,
                denied_tools,
                system_prompt_override,
                tool_schema_budget_tokens: product.tool_schema_budget_tokens,
                user_context: UserContext::default(),
                initial_context: viewed,
                scope_cancel: session_cancel.clone(),
            },
        );
        warn_findings(&main_agent_id, &findings);
        // 会话存的是运行时（审批、投递、休眠都经它）；句柄上其余动作用不着
        let main_runtime = main_agent.runtime().clone();
        let session = Arc::new(Session::new(crate::agent::sessions::session::SessionInit {
            id: id.clone(),
            agent_settings,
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
        session.watch_task_terminals();
        session.watch_tool_changes();
        self.catalog.insert(id, session);
        Ok(channels)
    }
}
