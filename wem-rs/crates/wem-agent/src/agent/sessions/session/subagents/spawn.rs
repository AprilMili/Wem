//! 派发：spawn_agent / spawn_copy_agent / fork 共用的造人路径，子 agent 的组件集与运行时。

use super::*;
use wem_agent_core::agent::runtime::{AgentProfile, PromptText};

use crate::agent::assembly::{birth_refusal, warn_findings};
use crate::agent::catalog::snapshot::CatalogSnapshot;
use crate::agent::config::{AgentRecord, BirthRecord, SessionAgentSettings};
use crate::agent::sessions::birth_check::{BirthCheckInput, BirthKind, HarnessScope, birth_check};
use crate::agent::sessions::harness::{
    self, HarnessConfig, HarnessSource, INLINE_CONFIG_NAME, MainScope, NamedHarness,
};

impl Session {
    /// 派发一个子 agent（spawn_agent 工具的内部实现）。
    /// 异步：立即返回 agent_id，子 agent 的执行在后台跑。
    /// 任务指令作为初始上下文注入（一条用户消息）。
    /// name：主 agent 给的可读标签（展示 + 寻址）；空 = 无名。本会话内唯一
    /// harness：这次用哪一份 harness 配置装这个子 agent（具名预设或内联配置）；
    /// None = 从主 agent 的配置派生
    pub async fn spawn_sub_agent(
        self: &Arc<Self>,
        task: &str,
        tools_override: Option<Vec<String>>,
        name: Option<String>,
        harness: Option<HarnessSource>,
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
        harness: Option<HarnessSource>,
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
        harness: Option<HarnessSource>,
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
        // 设置与出生事实一律从主 agent 那份派生：设置在活设置表里，出生事实在它的
        // 运行时上（出生档案只有内核那一份）。给了 harness 配置（具名预设或内联）就按
        // 那份装（模型、思考档、工具、提示词、预算都从它来），没给就照旧
        let main_key = crate::repo::agent_repo::main_agent_key(&self.id);
        let mut settings = self
            .settings_of(&main_key)
            .ok_or_else(|| "会话缺少主 agent 设置".to_string())?;
        let main_birth = {
            let rt = main_runtime.lock().await;
            BirthRecord::from_runtime(&rt)
        };
        // 子 agent 不继承身份段：自己的身份段下面按起点给
        let mut birth = BirthRecord {
            working_dir: main_birth.working_dir.clone(),
            budget_tokens: main_birth.budget_tokens,
            system_prompt_override: None,
            allowed_tools: None,
            denied_tools: Vec::new(),
        };
        let harness = self.harness_config_of(harness)?;
        // 身份段先落（措辞归文案组件），harness 的角色说明接在它后面
        birth.system_prompt_override = Some(match origin {
            SpawnOrigin::Fresh => self.deps.prompt.text(PromptText::SubAgentIdentity {
                parent: MAIN_AGENT_ID,
                task_summary: task,
            }),
            SpawnOrigin::Copy => self.deps.prompt.text(PromptText::CopyIdentity {
                origin: MAIN_AGENT_ID,
                task_summary: task,
            }),
        });
        // 出生检查在落 harness 配置之前一次查完：名单（此刻还没有允许名单，点名的那份在
        // 下面算）、harness 配置（越出主 agent 范围的在这里拒，一条都不落）、运行环境。
        // 模型按 harness 之前的那份查——配置里的模型由 harness::check 查解不解得出，
        // 凭据与档位以名册为准
        let catalog = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        self.check_sub_agent_birth(
            &agent_id,
            &settings,
            &birth,
            harness.as_ref().map(|(name, config)| HarnessScope {
                harness: NamedHarness { name, config },
                main: MainScope {
                    allowed_tools: main_birth.allowed_tools.as_deref(),
                    denied_tools: &main_birth.denied_tools,
                    budget_tokens: main_birth.budget_tokens,
                },
            }),
            &catalog,
        )?;
        if let Some((_, shape)) = &harness {
            harness::apply(
                &mut settings,
                &mut birth,
                shape,
                &self.deps.tools,
                &catalog.catalog,
            );
        }
        // 派发方点名的工具（harness 的 tools 与 spawn 的 tools 参数合流）：显式列表只能
        // 缩窄继承来的范围；缺省直接继承。合流后的请求名单在这里经 tool_allowlist 算成
        // 子 agent 的定稿允许名单（子 agent 拿不到的不在里面，写错名字出生报错）
        let requested = narrow(birth.allowed_tools.take(), tools_override)?;
        birth.allowed_tools = Some(self.sub_agent_allowed_tools(requested.as_deref())?);
        let initial_message = AgentMessage::user(task.to_string());
        let (trailing, is_copy) = match origin {
            // 白纸：只给任务书
            SpawnOrigin::Fresh => (vec![initial_message], false),
            // 复制：全量继承调用方此刻的上下文，任务书接在末尾
            SpawnOrigin::Copy => (vec![initial_message], true),
        };
        let record = AgentRecord {
            settings: settings.clone(),
            birth: birth.clone(),
        };
        let event_tx = self.new_member_stream(&agent_id);
        let agent = if is_copy {
            self.build_fork_runtime(
                &main_runtime,
                agent_id.clone(),
                settings,
                birth,
                trailing.clone(),
                Arc::new(event_tx.clone()),
            )
            .await?
        } else {
            self.build_sub_runtime(
                agent_id.clone(),
                settings,
                birth,
                trailing.clone(),
                Arc::new(event_tx.clone()),
            )
            .await?
        };
        let runtime = agent.runtime().clone();
        let prepared_run = AgentRuntime::prepare_run(runtime.clone(), Some(work_lease)).await;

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
                    record: &record,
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
                        pending_standby: false,
                    },
                );
                self.signal_metadata();
                Ok::<(), String>(())
            })
            .await?;
        Ok(agent_id)
    }

    /// 这次派发用哪一份 harness 配置，连同它在报错里的名字。具名的按名读，读不到就把
    /// 可用的名字列出来——不静默退回默认：派发的人得能一眼看出是名字写错了，还是
    /// 配置里根本没这一份。内联的原样交回，报错按它的参数名点名
    fn harness_config_of(
        &self,
        source: Option<HarnessSource>,
    ) -> Result<Option<(String, HarnessConfig)>, String> {
        let name = match source {
            None => return Ok(None),
            Some(HarnessSource::Inline(config)) => {
                return Ok(Some((INLINE_CONFIG_NAME.to_string(), config)));
            }
            Some(HarnessSource::Preset(name)) => name.trim().to_string(),
        };
        if name.is_empty() {
            return Ok(None);
        }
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

    /// 子 agent 的定稿允许名单：派发时点名的那份（harness 的 tools 与 spawn 的 tools
    /// 参数合流后），经 tool_allowlist 收进子 agent 的清单。None = 没点名，拿整份清单
    pub(super) fn sub_agent_allowed_tools(
        &self,
        requested: Option<&[String]>,
    ) -> Result<Vec<String>, String> {
        crate::agent::sessions::tool_allowlist::sub_agent_tools(&self.deps.tools, requested)
    }

    /// 子 agent 的出生检查（派发、fork、休眠唤醒三条路共用）：有 Error 就是那条报错
    ///（全部一次报出），没有就 warn 一条留痕。给了预设就一起查——派发在落预设之前调
    pub(super) fn check_sub_agent_birth(
        &self,
        agent_id: &str,
        settings: &SessionAgentSettings,
        birth: &BirthRecord,
        harness: Option<HarnessScope<'_>>,
        catalog: &CatalogSnapshot,
    ) -> Result<(), String> {
        let findings = birth_check(&BirthCheckInput {
            kind: BirthKind::SubAgent,
            registry: &self.deps.tools,
            catalog,
            allowed_tools: birth.allowed_tools.as_deref(),
            denied_tools: &birth.denied_tools,
            harness,
            settings,
            working_dir: &birth.working_dir,
        });
        if let Some(error) = birth_refusal(&findings) {
            return Err(error);
        }
        warn_findings(agent_id, &findings);
        Ok(())
    }

    /// 构造子 agent（spawn 出生 / 唤醒重建共用）。
    /// 事件流由成员身份持有，休眠唤醒时沿用同一个 epoch。
    /// 出生名单已在出生事实里定稿（见 spawn_sub_agent_with 与登记行）；出生检查由
    /// 调用方在调这里之前做
    pub(super) async fn build_sub_runtime(
        &self,
        agent_id: String,
        settings: SessionAgentSettings,
        birth: BirthRecord,
        initial_context: Vec<AgentMessage>,
        sink: Arc<wem_agent_core::agent::events::event_stream::AgentEventStream>,
    ) -> Result<wem_agent_core::agent::runtime::Agent, String> {
        self.birth_sub_agent(
            agent_id,
            settings,
            birth,
            initial_context,
            crate::agent::runtime::UserContext::default(),
            sink,
        )
        .await
    }

    /// 子 agent 的组件集：与主 agent 共享工具箱、执行资源、统计、文案、探针、设置、钩子、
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
                self.agent_settings.clone(),
                crate::repo::agent_repo::main_agent_key(&self.id),
            )),
            self.deps.context_factory(),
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
        components
    }

    /// 子 agent 的出生：出生档案在这里构造——设置表登记、组件集交给内核。出生检查由
    /// 各出生点在调这里之前做（check_sub_agent_birth），这里不再查。运行时才知道的
    /// 那几样（id、作用域、初始消息、用户上下文、取消令牌）与每次出生从产品设置现取的数
    ///（上下文额度、工具声明预算）由这里填
    async fn birth_sub_agent(
        &self,
        agent_id: String,
        settings: SessionAgentSettings,
        birth: BirthRecord,
        initial_context: Vec<AgentMessage>,
        user_context: crate::agent::runtime::UserContext,
        sink: Arc<wem_agent_core::agent::events::event_stream::AgentEventStream>,
    ) -> Result<wem_agent_core::agent::runtime::Agent, String> {
        let components = self.sub_components(&agent_id, sink).await;
        // 活的逐 agent 设置表：唤醒重建同样登记，路由与投影按 id 读得到
        self.agent_settings
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.clone(), settings.clone());
        let product = crate::agent::sessions::settings::load(&self.deps.settings);
        let profile = AgentProfile {
            id: agent_id.clone(),
            agent_id: Some(agent_id.clone()),
            scope_id: self.id.clone(),
            working_dir: birth.working_dir,
            budget_tokens: birth.budget_tokens,
            context_max_tokens: product
                .context_limits
                .max_tokens_for(crate::agent::AgentKind::Sub),
            allowed_tools: birth.allowed_tools,
            denied_tools: birth.denied_tools,
            system_prompt_override: birth.system_prompt_override,
            tool_schema_budget_tokens: product.tool_schema_budget_tokens,
            user_context,
            initial_context,
            scope_cancel: self.session_cancel.clone(),
        };
        Ok(wem_agent_core::agent::runtime::Agent::assemble(
            components, profile,
        ))
    }

    /// fork 出的子 agent（spawn 的复制 / fork_current）走和 spawn 一样的出生路径，
    /// 只是两样从主 agent 此刻的样子带过来：上下文、用户上下文。
    /// 上下文用转交视图全量带进出生档案的初始消息，出生时交给新的上下文管理器——
    /// 不裁历史、不重排、不换前缀（与主 agent 逐字节相同才吃得到前缀缓存），
    /// trailing 接在它后面（spawn 的任务书；fork 没有）。
    /// 权限引擎与 spawn 一样显式传入：克隆的是上下文，引擎共享（构造时交出，
    /// 不是构造后覆盖）。名单由调用方按子 agent 的清单算好放进出生事实：派发、管理
    /// 与用户通道不跟着上下文过来
    pub(super) async fn build_fork_runtime(
        &self,
        main_runtime: &Arc<Mutex<AgentRuntime>>,
        agent_id: String,
        settings: SessionAgentSettings,
        birth: BirthRecord,
        trailing: Vec<AgentMessage>,
        sink: Arc<wem_agent_core::agent::events::event_stream::AgentEventStream>,
    ) -> Result<wem_agent_core::agent::runtime::Agent, String> {
        let (context, user_context) = {
            let rt = main_runtime.lock().await;
            // fork 发生在工具执行中时，父的账里可能有没拿到结果的 tool_use：
            // 转交前修复配对
            let mut messages = rt.context_handle().messages().await;
            wem_agent_core::agent::tools::sanitize_transferred_messages(
                &mut messages,
                self.deps.prompt.as_ref(),
            );
            (messages, rt.user_context.clone())
        };
        let mut initial_context = context;
        initial_context.extend(trailing);
        self.birth_sub_agent(
            agent_id,
            settings,
            birth,
            initial_context,
            user_context,
            sink,
        )
        .await
    }
}

/// 派发方点名的工具只能缩窄 harness 落下的名单；两边都没点名就不点名（拿整份清单）。
/// 缩到空集是错的：等于让它没有任何工具
fn narrow(
    inherited: Option<Vec<String>>,
    requested: Option<Vec<String>>,
) -> Result<Option<Vec<String>>, String> {
    match requested.filter(|tools| !tools.is_empty()) {
        None => Ok(inherited),
        Some(requested) => match inherited {
            None => Ok(Some(requested)),
            Some(inherited) => {
                let narrowed: Vec<String> = inherited
                    .iter()
                    .filter(|name| requested.iter().any(|item| item == *name))
                    .cloned()
                    .collect();
                if narrowed.is_empty() {
                    return Err("子 agent 的工具列表与主 agent 的可用范围没有交集".to_string());
                }
                Ok(Some(narrowed))
            }
        },
    }
}

/// 名字是单行条上的短标签，不是句子（越界的截断，不报错）
fn normalize_agent_name(raw: Option<&str>) -> String {
    crate::text::truncate_chars(raw.unwrap_or("").trim(), 32)
}
