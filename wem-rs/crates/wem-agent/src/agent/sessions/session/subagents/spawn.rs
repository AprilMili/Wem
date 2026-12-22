//! 派发：spawn_agent / spawn_copy_agent / fork 共用的造人路径，子 agent 的组件集与运行时。

use super::*;

impl Session {
    /// 派发一个子 agent（spawn_agent 工具的内部实现）。
    /// 异步：立即返回 agent_id，子 agent 的执行在后台跑。
    /// 任务指令作为初始上下文注入（kind=User，sender=agent:main）。
    /// name：主 agent 给的可读标签（展示 + 寻址）；空 = 无名。本会话内唯一
    /// harness：按名读一份 harness 配置来装这个子 agent；None = 从主 agent 的配置派生
    pub async fn spawn_sub_agent(
        self: &Arc<Self>,
        task: &str,
        tools_override: Option<Vec<String>>,
        name: Option<String>,
        harness: Option<String>,
    ) -> Result<String, String> {
        self.spawn_sub_agent_with(
            crate::agent::sessions::agent_tools::SpawnOrigin::Fresh,
            task,
            tools_override,
            name,
            harness,
        )
        .await
    }

    /// 复制 agent：起点上下文克隆自调用方此刻的现场（全量继承），任务书接在后面
    pub async fn spawn_copy_agent(
        self: &Arc<Self>,
        task: &str,
        tools_override: Option<Vec<String>>,
        name: Option<String>,
        harness: Option<String>,
    ) -> Result<String, String> {
        self.spawn_sub_agent_with(
            crate::agent::sessions::agent_tools::SpawnOrigin::Copy,
            task,
            tools_override,
            name,
            harness,
        )
        .await
    }

    /// 造人的唯一路径：两种起点的差别只有初始上下文与身份段
    async fn spawn_sub_agent_with(
        self: &Arc<Self>,
        origin: crate::agent::sessions::agent_tools::SpawnOrigin,
        task: &str,
        tools_override: Option<Vec<String>>,
        name: Option<String>,
        harness: Option<String>,
    ) -> Result<String, String> {
        use crate::agent::sessions::agent_tools::SpawnOrigin;
        let work_lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能派发子 agent".to_string())?;
        let _pool = self.sub_pool_lock.clone().lock_owned().await;
        let agent_id = format!("sub-{}", uuid::Uuid::new_v4().simple());
        // 名字：规范化后必须在本会话内唯一（寻址按名字唯一匹配的前提）
        let name = normalize_agent_name(name.as_deref());
        // 名字是寻址键：撞上主 agent 的 id 就等于给主 agent 造了个同名影子，
        // 之后按名字找谁都不确定（工具侧同样先拒，这里是造人路径上的兜底）
        if name == MAIN_AGENT_ID {
            return Err(format!(
                "名字「{name}」是主 agent 的 id，会把它顶掉；换一个名字"
            ));
        }
        if self.sub_agent_name_taken(&name).await {
            return Err(format!(
                "名字「{name}」已被本会话另一个子 agent 占用，换一个"
            ));
        }
        let main_runtime = self.runtime();
        // 到顶需先释放一个（鼓励主动释放）；报错时直接列出候选，模型不必
        // 再查一次 agent_list 才知道能释放谁
        self.ensure_sub_pool_slot("新建", true).await?;
        // 配置一律从主 agent 那份派生：给了 harness 就按那份装（模型、工具、提示词、
        // 预算、压缩都从它来），没给就照旧。越出主 agent 范围的在那里当场拒
        let main_config = self
            .config_of(&crate::repo::agent_repo::main_agent_key(&self.id))
            .ok_or_else(|| "会话缺少主 agent 配置".to_string())?;
        let mut config = main_config.clone();
        let harness = self.harness_config_of(harness)?;
        if let Some((harness_name, shape)) = &harness {
            use crate::agent::tools::ToolSurface;
            let surface_main = crate::agent::sessions::tool_surface::SessionToolSurface::new(
                self.enabled_sources.clone(),
                crate::agent::AgentKind::Main,
            );
            let surface_sub = crate::agent::sessions::tool_surface::SessionToolSurface::new(
                self.enabled_sources.clone(),
                crate::agent::AgentKind::Sub,
            );
            // 工具名先过注册表别名表归一，收窄检查与落下的名单都按规范名
            let tools = shape
                .tools
                .as_ref()
                .map(|tools| self.deps.tools.canonicalize_names(tools));
            let catalog = crate::agent::catalog::snapshot::load(&self.deps.catalog);
            let policy = crate::agent::sessions::settings::load(&self.deps.settings)
                .context_policy
                .clone();
            crate::agent::sessions::harness::apply_to(
                &mut config,
                harness_name,
                shape,
                tools.as_deref(),
                &surface_main.names(&main_config.allowed_tools, &self.deps.tools),
                &surface_sub.names(&[], &self.deps.tools),
                &catalog.catalog,
                &policy,
            )?;
        }
        // 工具配置只保存筛选策略。显式列表只能缩窄主 agent 的可用范围；
        // 缺省直接继承策略。子角色特有的排除项在每次 Step 组装时统一应用。
        let narrow = |inherited: Vec<String>| -> Result<Vec<String>, String> {
            match tools_override.clone().filter(|tools| !tools.is_empty()) {
                None => Ok(inherited),
                Some(requested) if inherited.is_empty() => Ok(requested),
                Some(requested) => {
                    let narrowed: Vec<String> = inherited
                        .iter()
                        .filter(|name| requested.iter().any(|item| item == *name))
                        .cloned()
                        .collect();
                    if narrowed.is_empty() {
                        return Err("子 agent 的工具列表与主 agent 的可用范围没有交集".to_string());
                    }
                    Ok(narrowed)
                }
            }
        };
        config.allowed_tools = narrow(config.allowed_tools)?;
        let harness_prompt = harness
            .as_ref()
            .and_then(|(_, shape)| shape.prompt.as_deref());
        let initial_message = AgentMessage::user(task.to_string());
        let (config, trailing, is_copy) = match origin {
            // 白纸：只给任务书
            SpawnOrigin::Fresh => {
                config.system_prompt_override = Some(with_harness_prompt(
                    crate::agent::prompt::DefaultPrompt.sub_agent_identity(MAIN_AGENT_ID, task),
                    harness_prompt,
                ));
                (config, vec![initial_message.clone()], false)
            }
            // 复制：全量继承调用方此刻的上下文，任务书接在末尾
            SpawnOrigin::Copy => {
                config.system_prompt_override = Some(with_harness_prompt(
                    self.deps.prompt.copy_identity(MAIN_AGENT_ID, task),
                    harness_prompt,
                ));
                (config, vec![initial_message.clone()], true)
            }
        };
        let event_tx = self.new_member_stream(&agent_id);
        let agent = if is_copy {
            self.build_fork_runtime(
                &main_runtime,
                agent_id.clone(),
                config.clone(),
                trailing.clone(),
                Arc::new(event_tx.clone()),
            )
            .await
        } else {
            self.build_sub_runtime(
                agent_id.clone(),
                config.clone(),
                trailing.clone(),
                Arc::new(event_tx.clone()),
            )
            .await
        };
        let runtime = agent.runtime().clone();
        let prepared_run =
            AgentRuntime::prepare_run(runtime.clone(), self.id.clone(), Some(work_lease)).await;

        // 登记：成员表 + agents 表
        let summary = crate::text::truncate_chars(task.trim(), 80);
        let started_at = crate::time::now_iso();
        if let Some(db) = self.deps.db.as_ref() {
            crate::repo::agent_repo::start_sub_agent(
                db,
                crate::repo::agent_repo::SubAgentStart {
                    id: &agent_id,
                    origin_session: &self.id,
                    name: &name,
                    summary: &summary,
                    config: &config,
                    initial_messages: &trailing,
                    started_at: &started_at,
                },
            )?;
        }

        // 置 Running、起跑、登记、放行在 commit 里按固定顺序做：空档里进来的投递
        // 会把状态误判成空闲、在同一 runtime 上再起一轮（两轮并发写同一份上下文）
        prepared_run
            .commit(|| {
                self.register_member(
                    agent_id.clone(),
                    AgentEntry {
                        runtime: Some(runtime.clone()),
                        name: name.clone(),
                        summary: summary.clone(),
                        event_tx: event_tx.clone(),
                        last_active: std::time::Instant::now(),
                        observer_cancel: Some(tokio_util::sync::CancellationToken::new()),
                        transition: None,
                    },
                );
                self.signal_metadata();
                Ok::<(), String>(())
            })
            .await?;
        Ok(agent_id)
    }

    /// 按名读一份 harness 配置。读不到就把可用的名字列出来——不静默退回默认：
    /// 派发的人得能一眼看出是名字写错了，还是配置里根本没这一份
    fn harness_config_of(
        &self,
        name: Option<String>,
    ) -> Result<Option<(String, crate::agent::sessions::harness::HarnessConfig)>, String> {
        let Some(name) = name
            .map(|name| name.trim().to_string())
            .filter(|name| !name.is_empty())
        else {
            return Ok(None);
        };
        let settings = crate::agent::sessions::settings::load(&self.deps.settings);
        match settings.harness.get(&name) {
            Some(shape) => Ok(Some((name, shape.clone()))),
            None => {
                let names = settings.harness.names();
                let available = if names.is_empty() {
                    "（还没有配置任何一份 harness）".to_string()
                } else {
                    names.join("、")
                };
                Err(format!(
                    "没有名为「{name}」的 harness 配置；可用的有：{available}（配在 wem.json 的 agent.harness 段）"
                ))
            }
        }
    }

    /// 构造子 agent（spawn 出生 / 唤醒重建共用）。
    /// 事件流由成员身份持有，休眠唤醒时沿用同一个 epoch
    pub(super) async fn build_sub_runtime(
        &self,
        agent_id: String,
        config: AgentConfig,
        initial_context: Vec<AgentMessage>,
        sink: Arc<wem_agent_core::agent::events::event_stream::AgentEventStream>,
    ) -> wem_agent_core::agent::runtime::Agent {
        let components = self.sub_components(&agent_id, sink).await;
        // 活的逐 agent 配置表：唤醒重建同样登记，路由与投影按 id 读得到
        self.configs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.clone(), config.clone());
        let settings = crate::agent::sessions::settings::load(&self.deps.settings);
        let agent = crate::agent::assembly::create_agent(
            &config,
            crate::agent::assembly::AgentIdentity {
                agent_key: Some(agent_id.clone()),
                id: agent_id.clone(),
                initial_context,
                user_context: crate::agent::runtime::UserContext::default(),
                scope_cancel: self.session_cancel.clone(),
                context_max_tokens: settings
                    .context_limits
                    .max_tokens_for(crate::agent::AgentKind::Sub),
                global_policy: settings.context_policy.clone(),
            },
            components,
        );
        let catalog = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        crate::agent::assembly::warn_findings(
            &agent_id,
            &crate::agent::assembly::readiness(&config, &self.deps.tools, &catalog),
        );
        agent
    }

    /// 子 agent 的组件集：与主 agent 共享工具箱、执行资源、统计、文案、探针、配置、钩子、
    /// 产物存储；记录与事件流按 agent_id 各一份。权限引擎与主 agent 共用同一份
    ///（审批沉淀留在会话那份上），不是构造后覆盖
    async fn sub_components(
        &self,
        agent_id: &str,
        sink: Arc<wem_agent_core::agent::events::event_stream::AgentEventStream>,
    ) -> wem_agent_core::agent::runtime::ComponentSet {
        let permission = self.runtime().lock().await.permission();
        let recorder = Arc::new(crate::agent::storage::SessionRecorder::new(
            self.deps.sub_persist_fn(agent_id.to_string()),
            self.deps.sub_input_persist_fn(agent_id.to_string()),
            self.deps.snapshots.clone(),
            self.id.clone(),
            agent_id.to_string(),
        ));
        let mut components = wem_agent_core::agent::runtime::ComponentSet::new(
            Arc::new(crate::agent::sessions::model_selector::ConfigSelector::new(
                self.deps.catalog.clone(),
                self.configs.clone(),
                crate::repo::agent_repo::main_agent_key(&self.id),
            )),
            self.deps.context_factory(recorder.clone()),
            self.deps.prompt.clone(),
        );
        components.permission = permission;
        components.recorder = recorder;
        components.sink = sink;
        components.tools = self.deps.tools.clone();
        components.stats = self.deps.stats.clone();
        components.execution = self.execution.clone();
        components.hooks = self.deps.hooks.clone();
        components.artifacts = self.artifacts.clone();
        components.surface = Arc::new(
            crate::agent::sessions::tool_surface::SessionToolSurface::new(
                self.enabled_sources.clone(),
                crate::agent::AgentKind::Sub,
            ),
        );
        components
    }

    /// fork 出的子 agent（spawn 的复制 / fork_current）走和 spawn 一样的出生路径，
    /// 只是三样从主 agent 此刻的样子带过来：上下文、生效策略、用户上下文。
    /// 上下文用转交视图全量带进出生档案的初始消息，出生时交给新的上下文管理器——
    /// 不裁历史、不重排、不换前缀（与主 agent 逐字节相同才吃得到前缀缓存），
    /// trailing 接在它后面（spawn 的任务书；fork 没有）。
    /// 权限引擎与 spawn 一样显式传入：克隆的是上下文，引擎共享（构造时交出，
    /// 不是构造后覆盖）
    pub(super) async fn build_fork_runtime(
        &self,
        main_runtime: &Arc<Mutex<AgentRuntime>>,
        agent_id: String,
        config: AgentConfig,
        trailing: Vec<AgentMessage>,
        sink: Arc<wem_agent_core::agent::events::event_stream::AgentEventStream>,
    ) -> wem_agent_core::agent::runtime::Agent {
        let (context, policy, user_context) = {
            let rt = main_runtime.lock().await;
            // fork 发生在工具执行中时，父的账里可能有没拿到结果的 tool_use：
            // 转交前修复配对
            let mut messages = rt.context_handle().messages().await;
            wem_agent_core::agent::tools::sanitize_transferred_messages(&mut messages, &|id| {
                self.deps.prompt.lost_result_placeholder(id)
            });
            (messages, rt.context_policy.clone(), rt.user_context.clone())
        };
        let mut initial_context = context;
        initial_context.extend(trailing);
        let components = self.sub_components(&agent_id, sink).await;
        // 活的逐 agent 配置表：fork 出生同样登记（路由与投影按 id 读得到）
        self.configs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.clone(), config.clone());
        let settings = crate::agent::sessions::settings::load(&self.deps.settings);
        let agent = crate::agent::assembly::create_agent(
            &config,
            crate::agent::assembly::AgentIdentity {
                agent_key: Some(agent_id.clone()),
                id: agent_id.clone(),
                initial_context,
                user_context,
                scope_cancel: self.session_cancel.clone(),
                context_max_tokens: settings
                    .context_limits
                    .max_tokens_for(crate::agent::AgentKind::Sub),
                // 生效策略从主 agent 带来，盖过快照里的全局默认
                global_policy: policy,
            },
            components,
        );
        let catalog = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        crate::agent::assembly::warn_findings(
            &agent_id,
            &crate::agent::assembly::readiness(&config, &self.deps.tools, &catalog),
        );
        agent
    }
}

/// 名字是单行条上的短标签，不是句子（越界的截断，不报错）
fn normalize_agent_name(raw: Option<&str>) -> String {
    crate::text::truncate_chars(raw.unwrap_or("").trim(), 32)
}

/// 身份段后面接上 harness 配置给的角色说明。身份段不能丢——子 agent 得知道
/// 结果要交回谁；这一句只是加在它后面
fn with_harness_prompt(identity: String, prompt: Option<&str>) -> String {
    match prompt.map(str::trim).filter(|prompt| !prompt.is_empty()) {
        Some(prompt) => format!("{identity}\n\n{prompt}"),
        None => identity,
    }
}
