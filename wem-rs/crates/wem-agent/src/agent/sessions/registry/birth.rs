//! 主 agent 的出生：create 与 load 共用的一条装配路径，建 runtime、起事件转发、入表。

use super::*;

impl SessionRegistry {
    /// 装配会话（create/load 共用）：配置规整后的 AgentConfig + 重放产物 →
    /// 建 runtime + 起事件转发 + 入表。通道随传入的来：新会话是全新的纪元，
    /// 重建的会话认领停泊的那一份。交回的通道里还剩没被认领的子 Agent 流，
    /// 由调用方接着交给成员恢复
    pub(super) fn assemble_session(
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
            self.deps.context_factory(recorder.clone()),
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
                global_policy: settings.context_policy.clone(),
            },
            components,
        );
        let catalog = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        crate::agent::assembly::warn_findings(
            &main_agent_id,
            &crate::agent::assembly::readiness(&config, &self.deps.tools, &catalog),
        );
        // 会话存的是运行时（审批、投递、休眠都经它）；句柄上其余动作用不着
        let main_runtime = main_agent.runtime().clone();
        let session = Arc::new(Session::new(crate::agent::sessions::session::SessionInit {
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
}
