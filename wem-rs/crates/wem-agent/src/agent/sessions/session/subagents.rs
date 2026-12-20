//! Session 子 Agent 池：出生、生命周期、通信、休眠与唤醒。

use std::sync::Arc;

use crate::agent::config::AgentConfig;
use crate::agent::message::MessageKind;
use crate::agent::runtime::AgentRunState;
use crate::agent::sessions::MAIN_AGENT_ID;
use tokio::sync::Mutex;

use crate::agent::message::AgentMessage;

use crate::agent::runtime::{AgentRuntime, Delivered, Delivery, DoneCallback, RunCompletion};
use crate::agent::sessions::channels::SessionChannels;

use super::state::{AgentEntry, AgentTransition, Session};

impl Session {
    /// 池占用（已用, 上限）。agent_list 用它提示「接近上限，考虑释放」——
    /// 提醒出现在模型准备再派活的时候，而不是随便打断
    pub(crate) fn sub_pool_usage(&self) -> (usize, usize) {
        let max = crate::agent::sessions::settings::load(&self.deps.settings).max_sub_agents;
        (self.sub_count(), max)
    }

    /// 装载时的成员恢复：DB 里该会话的登记行以休眠态入成员表（不建 runtime——
    /// 唤醒时从执行流重放重建）。不做这步的话重启后模型看不到自己名下的子
    /// agent，cancel / release / 派活全部失败。事件流先认领停泊的那一份（上次
    /// 卸载时留下的，同一个纪元），没有才新建。
    ///
    /// pub(crate)：装载是集合的事（manager），恢复成员表是会话自己的事。
    pub(crate) fn restore_sub_agents(
        &self,
        rows: Vec<crate::repo::agent_repo::AgentRow>,
        mut channels: SessionChannels,
    ) {
        for row in rows {
            if row.kind != "sub" || row.status == "released" {
                continue;
            }
            if self.sub_agents.contains_key(&row.id) {
                continue;
            }
            self.sub_agents.insert(
                row.id.clone(),
                Arc::new(Mutex::new(AgentEntry {
                    runtime: None,
                    name: row.name,
                    summary: row.summary,
                    event_tx: channels
                        .take_member_stream(&row.id, || self.new_member_stream(&row.id)),
                    last_active: std::time::Instant::now(),
                    run: None,
                    transition: None,
                })),
            );
        }
    }

    /// 池容量判据（spawn / fork 共用）：待机 + 运行 + 休眠都占名额，
    /// 到顶就返回「先释放一个再 action」的拒绝文案。
    /// with_hint = 附上可释放候选清单——spawn 的报错读的人是模型，它接着
    /// 就要动手释放，清单省掉一次 agent_list；fork 由界面发起，清单是噪音
    async fn ensure_sub_pool_slot(&self, action: &str, with_hint: bool) -> Result<(), String> {
        let (used, max) = self.sub_pool_usage();
        if used < max {
            return Ok(());
        }
        let mut text = format!("子 agent 池已满（{used}/{max}）：先释放一个再{action}");
        if with_hint {
            text.push_str("。可优先释放：\n");
            text.push_str(&self.release_candidates_hint().await);
        }
        Err(text)
    }

    /// 可释放候选清单：已休眠的排最前（名额一样，唤醒成本最低），
    /// 其次空闲最久的。只取前几个——报错里列二十行没人读
    async fn release_candidates_hint(&self) -> String {
        let entries: Vec<(String, Arc<Mutex<AgentEntry>>)> = self
            .sub_agents
            .iter()
            .map(|e| (e.key().clone(), e.value().clone()))
            .collect();
        let mut rows: Vec<(bool, u64, String)> = Vec::new();
        for (id, entry) in entries {
            let entry = entry.lock().await;
            let hibernated = entry.runtime.is_none();
            let idle_min = entry.last_active.elapsed().as_secs() / 60;
            let label = if entry.name.is_empty() {
                format!("- {id}")
            } else {
                format!("- {} ({id})", entry.name)
            };
            rows.push((hibernated, idle_min, label));
        }
        rows.sort_by_key(|(hibernated, idle_min, _)| (!*hibernated, std::cmp::Reverse(*idle_min)));
        rows.iter()
            .take(5)
            .map(|(hibernated, idle_min, label)| {
                if *hibernated {
                    format!("{label}（已休眠）")
                } else {
                    format!("{label}（空闲 {idle_min}m）")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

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
                &catalog.catalog.list_models(),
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
        let prepared_run = AgentRuntime::prepare_run(
            runtime.clone(),
            self.id.clone(),
            Some(self.sub_done_callback(&agent_id)),
            Some(work_lease),
        )
        .await;

        // 活的逐 agent 配置表：派发即登记（路由与投影按 id 读得到）
        self.configs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.clone(), config.clone());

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
            .commit(|run| {
                self.sub_agents.insert(
                    agent_id.clone(),
                    Arc::new(Mutex::new(AgentEntry {
                        runtime: Some(runtime.clone()),
                        name: name.clone(),
                        summary: summary.clone(),
                        event_tx: event_tx.clone(),
                        last_active: std::time::Instant::now(),
                        run: Some(run.clone()),
                        transition: None,
                    })),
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
    async fn build_sub_runtime(
        &self,
        agent_id: String,
        config: AgentConfig,
        initial_context: Vec<AgentMessage>,
        sink: Arc<wem_agent_core::agent::events::event_stream::AgentEventStream>,
    ) -> wem_agent_core::agent::runtime::Agent {
        let components = self.sub_components(&agent_id, sink, &config).await;
        // 活的逐 agent 配置表：唤醒重建同样登记，路由与投影按 id 读得到
        self.configs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.clone(), config.clone());
        let settings = crate::agent::sessions::settings::load(&self.deps.settings);
        crate::agent::assembly::create_agent(
            &config,
            crate::agent::assembly::AgentIdentity {
                agent_key: Some(agent_id.clone()),
                id: agent_id,
                initial_context,
                user_context: crate::agent::runtime::UserContext::default(),
                scope_cancel: self.session_cancel.clone(),
                context_max_tokens: settings
                    .context_limits
                    .max_tokens_for(crate::agent::AgentKind::Sub),
                window: crate::agent::catalog::snapshot::load(&self.deps.catalog)
                    .catalog
                    .resolve_window(&config.model)
                    .1,
                global_policy: settings.context_policy.clone(),
            },
            components,
        )
    }

    /// 子 agent 的组件集：与主 agent 共享工具箱、执行资源、统计、文案、探针、配置、钩子、
    /// 产物存储；记录与事件流按 agent_id 各一份。权限引擎与主 agent 共用同一份
    ///（审批沉淀留在会话那份上），不是构造后覆盖
    async fn sub_components(
        &self,
        agent_id: &str,
        sink: Arc<wem_agent_core::agent::events::event_stream::AgentEventStream>,
        config: &AgentConfig,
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
            self.deps.context_factory(recorder.clone(), config),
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
    async fn build_fork_runtime(
        &self,
        main_runtime: &Arc<Mutex<AgentRuntime>>,
        agent_id: String,
        config: AgentConfig,
        trailing: Vec<AgentMessage>,
        sink: Arc<wem_agent_core::agent::events::event_stream::AgentEventStream>,
    ) -> wem_agent_core::agent::runtime::Agent {
        let (context, policy, user_context) = {
            let handle = main_runtime.lock().await.context_handle();
            (
                handle.transferable_messages().await,
                handle.policy().await,
                handle.user_context().await,
            )
        };
        let mut initial_context = context;
        initial_context.extend(trailing);
        let components = self.sub_components(&agent_id, sink, &config).await;
        let settings = crate::agent::sessions::settings::load(&self.deps.settings);
        crate::agent::assembly::create_agent(
            &config,
            crate::agent::assembly::AgentIdentity {
                agent_key: Some(agent_id.clone()),
                id: agent_id,
                initial_context,
                user_context,
                scope_cancel: self.session_cancel.clone(),
                context_max_tokens: settings
                    .context_limits
                    .max_tokens_for(crate::agent::AgentKind::Sub),
                window: crate::agent::catalog::snapshot::load(&self.deps.catalog)
                    .catalog
                    .resolve_window(&config.model)
                    .1,
                // 生效策略从主 agent 带来，盖过快照里的全局默认
                global_policy: policy,
            },
            components,
        )
    }

    /// 给子 agent 起一个执行（spawn 出生 / 派活 / 唤醒后复用）。
    /// 跑完统一走 complete_sub_agent 回待机
    /// 子 agent 一轮跑完的回调：Runtime 回待机（Idle），成员保留
    fn sub_done_callback(self: &Arc<Self>, agent_id: &str) -> DoneCallback {
        let session = self.clone();
        let agent_id = agent_id.to_string();
        Arc::new(move |completion| {
            let session = session.clone();
            let agent_id = agent_id.clone();
            Box::pin(async move { session.complete_sub_agent(&agent_id, completion).await })
        })
    }

    /// 子 agent 结束一轮任务：Runtime 回到 Idle，成员继续保留。
    /// 取消或释放已经开始时，由对应操作负责收尾，这里直接跳过。
    pub async fn complete_sub_agent(self: &Arc<Self>, agent_id: &str, completion: RunCompletion) {
        let Some(entry) = self
            .sub_agents
            .get(agent_id)
            .map(|entry| entry.value().clone())
        else {
            return;
        };
        let mut entry = entry.lock().await;
        if entry.transition.is_some() {
            return;
        }
        let Some(runtime) = entry.runtime.clone() else {
            return;
        };
        let result = completion.result;
        // 摘要 = 最后一条 assistant 文本的尾部（没有则提示无输出）
        let summary = {
            let cm = runtime.lock().await.context_manager.clone();
            let messages = cm.messages().await;
            messages
                .iter()
                .rev()
                .find(|m| m.kind() == &MessageKind::Assistant)
                .and_then(|m| m.text_content().map(str::to_string))
                .map(|t| crate::text::truncate_chars(t.trim(), 400))
                .unwrap_or_else(|| "(无文本输出)".into())
        };
        // 摘要读取有 await，之后重新取运行锁并校验代数。从这里到任务表、
        // 成员表、DB 落定期间运行锁不释放，新的投递无法插进半提交状态。
        let mut rt = runtime.lock().await;
        if rt.run_generation != completion.generation {
            return;
        }
        entry.last_active = std::time::Instant::now();
        // 名字查询（agent_label）要拿成员锁，先放行；之后的落定由运行锁守着
        drop(entry);
        // 执行收尾设了 Completed，这里覆盖回 Idle（子 agent 的常态是待机）
        rt.set_state(AgentRunState::Idle);
        // 失败兜底：子 agent 对主 agent 的承诺是「结果经 send_to_main 到达」。
        // run 半途失败（如 provider 连续 5xx）时没有谁兜底。
        // 父侧只能靠人肉发现「没回话」。
        // 本轮还没汇报过的失败走同一条通知路补一条讣告。
        // 已汇报过的失败不再打扰，主动中止到不了这里（transition 挡）
        let unreported_failure = match &result {
            Err(reason) if !rt.sent_to_main_this_run() => Some(reason.clone()),
            _ => None,
        };
        let outcome_summary = match &result {
            Ok(()) => summary.clone(),
            Err(reason) => {
                crate::text::truncate_chars(&format!("失败：{reason}\n{summary}"), 1_000)
            }
        };
        // 持久登记更新为待机（状态列随生命周期走，不再是终态）；失败原因
        // 同时留在 outcome_summary，重启后仍能区分“没输出”与“执行失败”。
        if let Some(db) = self.deps.db.as_ref() {
            crate::repo::agent_repo::update_status(
                db,
                agent_id,
                AgentRunState::Idle.as_str(),
                &outcome_summary,
            );
        }
        drop(rt);
        self.signal_metadata();
        if let Some(reason) = unreported_failure {
            let name = self.agent_label(agent_id).await;
            self.inbox.notify(
                crate::agent::sessions::notice_bus::Notice::sub_agent_report(
                    agent_id,
                    name,
                    format!(
                        "子 agent run 失败，任务未完成：{reason}\n它已回待机；需要的话用 \
                     send_to_sub_agent 唤醒它继续，或 release_agent 释放。"
                    ),
                ),
            );
        }
    }

    /// 中止子 agent 当前任务（session.cancel_sub_agent RPC）：取消并等待当前
    /// Run 退出，再回待机。没在跑就安静返回（客户端连点两下不该报错）。
    /// agent_id 可传 id 或名字
    pub async fn cancel_sub_agent(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let session = self.clone();
        let needle = agent_id.to_string();
        run_detached("子 agent 取消", async move {
            session.cancel_sub_agent_inner(&needle).await
        })
        .await
    }

    async fn cancel_sub_agent_inner(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭".to_string())?;
        let agent_id = self
            .resolve_agent(agent_id)
            .await
            .ok_or_else(|| format!("子 agent {agent_id} 不存在（传 id 或名字）"))?;
        let Some(entry) = self
            .sub_agents
            .get(&agent_id)
            .map(|entry| entry.value().clone())
        else {
            return Err(format!("子 agent {agent_id} 不存在"));
        };
        self.interrupt_running_turn(&agent_id, &entry).await;
        Ok(())
    }

    /// 打断子 agent 正在跑的那一轮（stop_sub_agent 工具）：取消令牌、等本轮退出、
    /// 落回空闲（上下文与成员都在，之后照样能派活），并回一条通知给主 agent——
    /// 被打断的那一轮不会再有结果交回，不通知它就会一直等。
    ///
    /// 没在跑（待机 / 休眠 / 正在释放）是明确的错误，不是静默成功：这个只打断
    /// 一轮，删成员腾池位是 release_agent 的事。agent_id 可传 id 或名字
    pub async fn stop_sub_agent(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let session = self.clone();
        let needle = agent_id.to_string();
        run_detached("子 agent 打断", async move {
            session.stop_sub_agent_inner(&needle).await
        })
        .await
    }

    async fn stop_sub_agent_inner(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭".to_string())?;
        let agent_id = self
            .resolve_agent(agent_id)
            .await
            .ok_or_else(|| format!("子 agent {agent_id} 不存在（传 id 或名字）"))?;
        let Some(entry) = self
            .sub_agents
            .get(&agent_id)
            .map(|entry| entry.value().clone())
        else {
            return Err(format!("子 agent {agent_id} 不存在"));
        };
        if !self.interrupt_running_turn(&agent_id, &entry).await {
            return Err(format!(
                "子 agent {agent_id} 现在没在跑：要派活用 send_to_sub_agent；要把它删掉腾池位用 release_agent"
            ));
        }
        let name = self.agent_label(&agent_id).await;
        self.inbox.notify(
            crate::agent::sessions::notice_bus::Notice::sub_agent_report(
                &agent_id,
                name,
                "当前这一轮已被主 agent 打断（未回报结果）。它已回待机、上下文保留：\
                 要它继续就再派活（send_to_sub_agent），不要了就 release_agent 释放。"
                    .to_string(),
            ),
        );
        Ok(())
    }

    /// 打断在跑的那一轮：置 Cancel 过渡 → 取消本轮令牌 → 等本轮退出 → 复位过渡
    /// 并置空闲。返回 true = 确实打断了一轮；false = 它没在跑（待机 / 休眠 /
    /// 正在被释放或启动），什么都没动。调用方决定这是报错（模型工具）还是安静
    /// 返回（RPC）
    async fn interrupt_running_turn(&self, agent_id: &str, entry: &Arc<Mutex<AgentEntry>>) -> bool {
        let (runtime, run) = {
            let mut entry = entry.lock().await;
            if entry.transition.is_some() {
                return false;
            }
            let Some(runtime) = entry.runtime.clone() else {
                return false;
            };
            // 在跑 = 运行时忙（Running / WaitingForUser）。待机（Idle / Settled）与
            // 休眠都不算：那两档没有能打断的一轮
            if !runtime.lock().await.is_busy() {
                return false;
            }
            entry.transition = Some(AgentTransition::Cancel);
            (runtime, entry.run.clone())
        };
        runtime.lock().await.cancel.cancel();
        if let Some(run) = run {
            run.wait().await;
        }
        let mut entry = entry.lock().await;
        if entry.transition != Some(AgentTransition::Cancel) {
            return false;
        }
        entry.transition = None;
        entry.last_active = std::time::Instant::now();
        // 收尾回调被过渡挡住（见 complete_sub_agent），状态归位要在这里做：
        // 打断后它就是待机，不是停在一轮的终态上
        runtime.lock().await.set_state(AgentRunState::Idle);
        if let Some(db) = self.deps.db.as_ref() {
            crate::repo::agent_repo::update_status(
                db,
                agent_id,
                AgentRunState::Idle.as_str(),
                "被主 agent 中止",
            );
        }
        drop(entry);
        self.signal_metadata();
        true
    }

    /// 释放子 agent：阻断新投递，取消并等待当前 Run，再销毁运行时、
    /// 移出成员表。日志保留为归档。agent_id 可传 id 或名字
    pub async fn release_sub_agent(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let session = self.clone();
        let needle = agent_id.to_string();
        run_detached("子 agent 释放", async move {
            session.release_sub_agent_inner(&needle).await
        })
        .await
    }

    async fn release_sub_agent_inner(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭".to_string())?;
        let agent_id = self
            .resolve_agent(agent_id)
            .await
            .ok_or_else(|| format!("子 agent {agent_id} 不存在（传 id 或名字）"))?;
        let Some(entry) = self
            .sub_agents
            .get(&agent_id)
            .map(|entry| entry.value().clone())
        else {
            return Err(format!("子 agent {agent_id} 不存在"));
        };
        let (summary, runtime, run) = {
            let mut entry = entry.lock().await;
            entry.transition = Some(AgentTransition::Release);
            (
                entry.summary.clone(),
                entry.runtime.clone(),
                entry.run.clone(),
            )
        };
        if let Some(rt) = runtime.as_ref() {
            rt.lock().await.cancel.cancel();
        }
        if let Some(run) = run {
            run.wait().await;
        }
        // 任务跟着 agent 走，agent 亡任务亡：释放前终止它名下所有
        // 还在跑的后台命令——不留孤儿进程（进程的 OS 生命周期
        // 不比 agent 的会话生命周期长）
        let owned: Vec<_> = self
            .tasks
            .list()
            .into_iter()
            .filter(|task| task.agent_id == agent_id && !task.status.is_terminal())
            .collect();
        for task in &owned {
            if let Some(stop) = &task.stop {
                let _ = stop.stop().await;
            }
        }
        if let Some(db) = self.deps.db.as_ref() {
            crate::repo::agent_repo::release_agent(db, &agent_id, &summary)?;
        }
        let _pool = self.sub_pool_lock.lock().await;
        self.sub_agents.remove(&agent_id);
        self.signal_metadata();
        Ok(())
    }

    /// fork 当前主 agent 到后台（fork_current 工具）：克隆主 runtime 成子 agent
    /// （保留上下文与权限的运行时状态），主 agent 让出前台（cancel 当前执行回空闲）
    pub async fn fork_current(self: &Arc<Self>) -> Result<String, String> {
        let work_lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能 fork".to_string())?;
        let _pool = self.sub_pool_lock.clone().lock_owned().await;
        let main_runtime = self.runtime();
        let agent_id = format!("sub-{}", uuid::Uuid::new_v4().simple());
        // fork 由界面发起，报错只给人看：不附候选清单
        self.ensure_sub_pool_slot("fork", false).await?;
        // 克隆主 runtime 的上下文，改身份成子 agent（id/parent；恢复侧恒为 Sub）。
        // 工具筛选策略原样继承，子角色排除项由 Step 组装统一应用。
        let main_config = self
            .config_of(&crate::repo::agent_repo::main_agent_key(&self.id))
            .ok_or_else(|| "会话缺少主 agent 配置".to_string())?;
        // 子 agent 的执行端与主分流：自己的事件通道 + 子流 persist
        let sub_tx = self.new_member_stream(&agent_id);
        let runtime = self
            .build_fork_runtime(
                &main_runtime,
                agent_id.clone(),
                main_config.clone(),
                Vec::new(),
                Arc::new(sub_tx.clone()),
            )
            .await
            .runtime()
            .clone();
        let prepared_run = AgentRuntime::prepare_run(
            runtime.clone(),
            self.id.clone(),
            Some(self.sub_done_callback(&agent_id)),
            Some(work_lease),
        )
        .await;

        // fork 同样登记活配置：路由按 id 读得到这一份
        self.configs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.clone(), main_config.clone());

        let session = self.clone();
        run_detached("fork 提交", async move {
            let _pool = _pool;
            let started_at = crate::time::now_iso();
            if let Some(db) = session.deps.db.as_ref() {
                crate::repo::agent_repo::start_sub_agent(
                    db,
                    crate::repo::agent_repo::SubAgentStart {
                        id: &agent_id,
                        origin_session: &session.id,
                        name: "",
                        summary: "fork 自主 agent",
                        config: &main_config,
                        // fork 的上下文继承走 build_fork_runtime（经 context_handle
                        // 转交视图全量拿），登记时没有额外的尾随消息
                        initial_messages: &[],
                        started_at: &started_at,
                    },
                )?;
            }

            // 同 spawn_sub_agent：置 Running、起跑、登记、放行在 commit 里做
            prepared_run
                .commit(|run| {
                    session.sub_agents.insert(
                        agent_id.clone(),
                        Arc::new(Mutex::new(AgentEntry {
                            runtime: Some(runtime.clone()),
                            name: String::new(),
                            summary: "fork 自主 agent".into(),
                            event_tx: sub_tx.clone(),
                            last_active: std::time::Instant::now(),
                            run: Some(run.clone()),
                            transition: None,
                        })),
                    );
                    session.signal_metadata();
                    Ok::<(), String>(())
                })
                .await?;
            main_runtime.lock().await.cancel.cancel();
            Ok(agent_id)
        })
        .await
    }

    /// 空闲休眠扫描（单个会话）：Idle 且超过 timeout → 真休眠（销毁 runtime，
    /// 释放内存）。配置在 agents，对话在 agent_messages，唤醒时
    /// 从流重放。由 watchers 的定时循环调用
    pub async fn hibernate_idle_sub_agents(&self, timeout: std::time::Duration) {
        let Some(_lease) = self.work_lease().await else {
            return;
        };
        let candidates: Vec<(String, Arc<Mutex<AgentEntry>>)> = self
            .sub_agents
            .iter()
            .map(|entry| (entry.key().clone(), entry.value().clone()))
            .collect();
        let mut changed = false;
        for (key, entry) in candidates {
            let (runtime, run) = {
                let entry = entry.lock().await;
                if entry.transition.is_some() || entry.last_active.elapsed() < timeout {
                    continue;
                }
                let Some(runtime) = entry.runtime.clone() else {
                    continue;
                };
                (runtime, entry.run.clone())
            };
            // 非阻塞判断这一轮是否真的跑完。
            // 等待语义会把整轮扫描钉在第一个候选上（run 句柄在正常收尾后不会从成员表清掉，不能按「有没有句柄」判断）。
            // 一旦卡住，后面的 agent 就再也不会被检查。
            // 表现正是「空闲很久也没休眠」
            if run.as_ref().is_some_and(|handle| !handle.is_done()) {
                continue;
            }
            // 有后台任务在跑就不是「真空闲」：休眠会销毁 runtime，而任务完成
            // 通知还要送到它这里——先等任务收束，下一轮扫描再看
            if self
                .tasks
                .list()
                .iter()
                .any(|task| task.agent_id == key && !task.status.is_terminal())
            {
                continue;
            }
            let mut entry = entry.lock().await;
            if entry.transition.is_some()
                || !entry
                    .runtime
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &runtime))
            {
                continue;
            }
            // 复查必须在这把 entry 锁里做：deliver_to_sub_agent 全程持 entry 锁、
            // 加锁顺序同为 entry → runtime。
            // 若先在外面复查、再进来摘除，中间刚落的一轮会被连 runtime 一起摘掉，而它仍持有 Arc 在跑。
            // 之后投递又按「休眠唤醒」重建第二份 runtime，同一 agent 的历史被两处并发写
            {
                let rt = runtime.lock().await;
                if !rt.is_quiescent() {
                    continue;
                }
            }
            if entry.run.as_ref().is_some_and(|handle| !handle.is_done()) {
                continue;
            }
            entry.runtime = None;
            entry.run = None;
            changed = true;
            tracing::info!(agent = %key, "子 agent 空闲休眠：runtime 已释放，唤醒时从执行流重放");
            if let Some(db) = self.deps.db.as_ref() {
                crate::repo::agent_repo::update_status(db, &key, "hibernated", "");
            }
        }
        if changed {
            self.signal_metadata();
        }
    }

    /// 主 agent 给子 agent 派活 / 追加指令（send_to_sub_agent 主→子方向）。
    /// 透明处理三种现场：运行中追加指令、Idle 起执行派活、
    /// Hibernated 从流重放重建 runtime 再派活。唤醒对上层透明
    pub async fn send_to_sub_agent(
        self: &Arc<Self>,
        agent_id: &str,
        text: &str,
    ) -> Result<(), String> {
        self.deliver_to_sub_agent(
            agent_id,
            crate::agent::sessions::notice_bus::Notice::user(text.to_string()),
        )
        .await
    }

    pub(crate) async fn deliver_to_sub_agent(
        self: &Arc<Self>,
        agent_id: &str,
        notice: crate::agent::sessions::notice_bus::Notice,
    ) -> Result<(), String> {
        let run_lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能投递子 agent".to_string())?;
        let agent_id = self
            .resolve_agent(agent_id)
            .await
            .ok_or_else(|| format!("子 agent {agent_id} 不存在（传 id 或名字）"))?;
        let entry = self
            .sub_agents
            .get(&agent_id)
            .map(|entry| entry.value().clone())
            .ok_or_else(|| format!("子 agent {agent_id} 不存在"))?;
        let mut entry = entry.lock().await;
        if entry.transition.is_some() {
            return Err(format!("子 agent {agent_id} 正在关闭或启动"));
        }
        use crate::agent::inbox::DeliveryTiming;
        // 统一入口投递：忙则入队等边界、空闲则起一轮。不再直插上下文——
        // 直插会落进「tool_use 已落、tool_result 未落」的执行窗口，撞散配对
        // 与主 agent 同一判据：周期进度只入队；静默保底提醒会叫醒空闲
        // 子 agent，让它有机会检查或停止卡住的任务
        let wake = notice.wakes();
        let on_done = Some(self.sub_done_callback(&agent_id));
        // 注入消息统一由 Notice::to_message 构造（与主 agent 投递路径同一份拼写）
        let msg = notice.to_message();
        // 摘要取注入文本的头部（带来源标签）——msg 随投递按值移走，先取出
        let summary_text = msg.text_content().unwrap_or_default().to_string();

        let runtime = entry.runtime.clone();
        let outcome = if let Some(runtime) = runtime {
            // 忙闲判据与 deliver 同源（is_busy）：完成回调把子 agent 归位
            // Idle 前有一个短暂的 Settled 窗口，按 state == Idle 会误判成
            // 忙而改走 Steer——消息进了队列却没有轮在跑，晾到下次投递
            let mode = if !runtime.lock().await.is_busy() {
                DeliveryTiming::NextTurn
            } else {
                DeliveryTiming::NextStep
            };
            AgentRuntime::deliver(
                &runtime,
                &self.id,
                Delivery {
                    input: notice.source.clone().queued(msg, mode),
                    request_id: None,
                    on_done,
                    run_lease: Some(run_lease),
                    wake,
                },
            )
            .await?
        } else {
            // 休眠：从 agents 恢复配置、重放消息历史恢复窗口，再走统一入口。
            let history = self.deps.agent_message_log(&agent_id);
            let config = self
                .deps
                .db
                .as_ref()
                .and_then(|db| crate::repo::agent_repo::get_config(db, &agent_id))
                .ok_or_else(|| format!("子 Agent {agent_id} 缺少当前配置"))?;
            let viewed = history.effective_messages()?;
            let runtime = self
                .build_sub_runtime(
                    agent_id.clone(),
                    config,
                    viewed,
                    Arc::new(entry.event_tx.clone()),
                )
                .await
                .runtime()
                .clone();
            let outcome = AgentRuntime::deliver(
                &runtime,
                &self.id,
                Delivery {
                    input: notice.source.clone().queued(msg, DeliveryTiming::NextTurn),
                    request_id: None,
                    on_done,
                    run_lease: Some(run_lease),
                    wake,
                },
            )
            .await?;
            entry.runtime = Some(runtime);
            outcome
        };

        let started = matches!(&outcome, Delivered::Started(_));
        if let Delivered::Started(run) = outcome {
            entry.run = Some(run);
        }
        if started {
            entry.summary = crate::text::truncate_chars(summary_text.trim(), 80);
            entry.last_active = std::time::Instant::now();
            if let Some(db) = self.deps.db.as_ref() {
                crate::repo::agent_repo::update_summary_and_status(
                    db,
                    &agent_id,
                    AgentRunState::Running.as_str(),
                    &entry.summary,
                    "",
                );
            }
        }
        self.signal_metadata();
        Ok(())
    }

    /// 子 agent 发消息给主 agent（send_to_main 子→主方向）：
    /// 询问或通告结束。注入主 agent 上下文
    pub async fn sub_send_to_main(
        self: &Arc<Self>,
        from_id: &str,
        text: &str,
    ) -> Result<(), String> {
        let agent_id = self
            .resolve_agent(from_id)
            .await
            .ok_or_else(|| format!("子 agent {from_id} 不存在（传 id 或名字）"))?;
        let entry = self
            .sub_agents
            .get(&agent_id)
            .map(|entry| entry.value().clone())
            .ok_or_else(|| format!("子 agent {agent_id} 不存在"))?;
        let runtime = {
            let entry = entry.lock().await;
            entry
                .runtime
                .clone()
                .ok_or_else(|| format!("子 agent {agent_id} 已休眠"))?
        };
        let Some(_lease) = self.work_lease().await else {
            return Err("会话正在关闭，消息未送达".to_string());
        };
        let name = self.agent_label(&agent_id).await;
        self.inbox.notify(
            crate::agent::sessions::notice_bus::Notice::sub_agent_report(
                &agent_id,
                name,
                text.to_string(),
            ),
        );
        runtime.lock().await.mark_sent_to_main();
        Ok(())
    }
}

/// 在独立任务里跑完一次登记 / 清理，再等它结束。
///
/// 这一层不是为了把 async 块包得好看：清理必须脱离调用方 future 的生命周期
/// 完成。取消与释放先把 transition 置成 Cancel / Release，再取消并等这一轮
/// 退出，最后复位。如果这些步骤直接挂在调用方的 future 上，调用方（RPC 请求 /
/// 工具执行）被取消时清理就停在取消点——transition 永远挂在 Cancel / Release
/// 上，这个成员之后的投递与休眠扫描全被「正在关闭或启动」挡住。
async fn run_detached<T>(
    label: &str,
    work: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
{
    // 独立任务的 panic 不会传播到调用方，只能在这一层翻成错误
    tokio::spawn(work)
        .await
        .map_err(|error| format!("{label}任务异常退出: {error}"))?
}

/// 子 agent 名字规范化：去首尾空白；空 = 无名（空串）。上限 32 字符——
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
