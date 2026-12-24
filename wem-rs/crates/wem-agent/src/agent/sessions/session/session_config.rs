//! 会话级设置的落库：模型、思考档位、来源开关与持久化。出生事实不在这里改——
//! 它出生时定下，运行中不动
//!
//! 变化的理由：可调的旋钮会变（模型、思考档位、可选来源）；落库纪律不变——
//! 同一张设置表的读改写由 `settings_write` 串行，持久层 IO 在这把锁下一次做成；
//! 运行时锁只包住取上下文句柄与预算的瞬间，上下文管理器的 set_budget 在锁外等。

use std::sync::Arc;

use tokio::sync::Mutex;
use wem_agent_core::agent::tools::AgentToolSet;
use wem_agent_core::model::ThinkingLevel;

use crate::agent::config::{AgentRecord, SessionAgentSettings};
use crate::agent::runtime::AgentRuntime;
use crate::agent::sessions::MAIN_AGENT_ID;
use crate::repo::agent_repo::main_agent_key;

use super::state::Session;

impl Session {
    /// 切换模型。agent_id 缺省（或 main）= 主 agent；其余按现有寻址规则
    ///（id 或派发时给的名字）解析成子 agent 成员。
    ///
    /// 生效时机是下一轮：每轮开头的 resolve_turn_model 重新读设置，本轮
    /// 已冻结的模型与窗口不变——所以这里既不打断运行中的一轮，也不为它失败
    /// 回滚。成功后推一次元数据，roster 里的 model 随之更新（界面芯片跟上）
    pub async fn set_agent_model(
        &self,
        agent_id: Option<&str>,
        model: String,
    ) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能切换模型".to_string())?;
        let target = match agent_id.map(str::trim).filter(|id| !id.is_empty()) {
            None => MAIN_AGENT_ID.to_string(),
            Some(needle) => self
                .resolve_agent(needle)
                .await
                .ok_or_else(|| format!("agent {needle} 不存在"))?,
        };
        let model = self.registered_model(model)?;
        if target == MAIN_AGENT_ID {
            self.set_main_model(model).await?;
        } else {
            self.set_sub_model(&target, model).await?;
        }
        self.signal_metadata();
        Ok(())
    }

    /// 改一个子 agent 的会话级设置：模型与思考档，下一步生效（每个 step 边界重新解析，
    /// 正在跑的那一步照旧）。目标按 id 或名字寻址；model 与 thinking 至少给一项，
    /// 两项都不给当场拒。
    /// 模型走 set_agent_model 同一条校验（必须已注册）；思考档不校验——要的档模型不支持
    /// 时照常夹取，夹过的事实进名册。主 agent 不归这里改：它的模型与思考档由用户切
    ///
    /// 两项合一次写：分两步时第二步落库失败，第一步已在内存与库里生效、额度也已广播，
    /// 回给调用方的那个错就是假的
    pub async fn configure_sub_agent(
        &self,
        target: &str,
        model: Option<String>,
        thinking: Option<ThinkingLevel>,
    ) -> Result<(), String> {
        if model.is_none() && thinking.is_none() {
            return Err("至少给 model 与 thinking 之一：两样都不改就不要调用".to_string());
        }
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能改子 agent 的设置".to_string())?;
        let target_id = self
            .resolve_agent(target)
            .await
            .ok_or_else(|| format!("子 agent {target} 不存在（传 id 或名字）"))?;
        if target_id == MAIN_AGENT_ID {
            return Err("只能改子 agent 的设置；主 agent 的模型与思考档由用户切换".to_string());
        }
        let model = model
            .map(|model| self.registered_model(model))
            .transpose()?;
        let model_changed = model.is_some();
        let runtime = self
            .update_sub_settings(&target_id, |settings| {
                if let Some(model) = model {
                    settings.model = model;
                }
                if let Some(thinking) = thinking {
                    settings.thinking = Some(thinking);
                }
            })
            .await?;
        self.signal_metadata();
        if model_changed && let Some(runtime) = runtime {
            Self::publish_context_budget(&runtime).await;
        }
        Ok(())
    }

    /// 模型名的唯一入口校验：空串落全局默认，未注册、裸模型名多端点歧义当场拒绝
    /// （设置里留一个解析不了的名字，之后每轮都只是「模型未注册」的失败轮）。
    /// `<端点>/<模型>` 与唯一的裸模型名都认，落回设置的是能唯一指到那个模型的最短
    /// 写法（全目录只一家声明时是裸模型名，多家声明同一模型时是 `<端点>/<模型>`）
    fn registered_model(&self, model: String) -> Result<String, String> {
        let current = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        let registry = &current.catalog;
        let entry = registry.resolve(&model)?;
        Ok(registry.model_reference(entry))
    }

    async fn set_main_model(&self, model: String) -> Result<(), String> {
        let _settings = self.settings_write.lock().await;
        let key = main_agent_key(&self.id);
        let old_settings = self
            .settings_of(&key)
            .ok_or_else(|| "会话缺少主 agent 设置".to_string())?;
        let mut new_settings = old_settings.clone();
        new_settings.model = model;
        if let Err(error) = self.persist_main_settings(&new_settings) {
            self.remember_settings(&key, &old_settings);
            return Err(error);
        }
        self.remember_settings(&main_agent_key(&self.id), &new_settings);
        drop(_settings);
        Self::publish_context_budget(&self.runtime()).await;
        Ok(())
    }

    /// 子 agent 的模型切换：换了模型窗口可能跟着换，有运行时就立刻把新额度推进上下文
    /// 管理器并广播——空闲时没有别的事件，界面的 ctx% 否则要等下一轮才换分母
    async fn set_sub_model(&self, agent_id: &str, model: String) -> Result<(), String> {
        let runtime = self
            .update_sub_settings(agent_id, |settings| settings.model = model)
            .await?;
        if let Some(runtime) = runtime {
            Self::publish_context_budget(&runtime).await;
        }
        Ok(())
    }

    /// 子 agent 的会话级设置改写（模型、思考档共用）：有运行时改内存设置并落库（失败
    /// 回滚）；休眠成员（runtime 已销毁）直接写库，唤醒时按库里那份设置重建运行时。
    /// 交回它的运行时句柄（休眠 = None）：换了模型的调用方要按新窗口推进额度
    async fn update_sub_settings(
        &self,
        agent_id: &str,
        update: impl FnOnce(&mut SessionAgentSettings),
    ) -> Result<Option<Arc<Mutex<AgentRuntime>>>, String> {
        // 读旧值、落库、写回内存是一整段：两个并发设置写（或与来源开关交错）
        // 各自读到同一份旧值再互相覆盖，会丢一项、库与内存分叉
        let _settings = self.settings_write.lock().await;
        let entry = self
            .sub_agents
            .get(agent_id)
            .map(|entry| entry.value().clone())
            .ok_or_else(|| format!("agent {agent_id} 不存在"))?;
        let runtime = entry.lock().await.runtime.clone();
        match runtime {
            // 落库与写回内存都在 settings_write 下：持久层失败时内存表仍是旧值
            Some(runtime) => {
                let old_settings = self
                    .settings_of(agent_id)
                    .ok_or_else(|| format!("agent {agent_id} 缺少登记设置"))?;
                let mut new_settings = old_settings.clone();
                update(&mut new_settings);
                if let Err(error) = self.persist_agent_settings(agent_id, &new_settings) {
                    self.remember_settings(agent_id, &old_settings);
                    return Err(error);
                }
                self.remember_settings(agent_id, &new_settings);
                Ok(Some(runtime))
            }
            // 休眠：库里那份设置就是它的全部状态，写进去即等于改了设置。
            // 没有运行时就没有事件流，换模型后的新额度由唤醒那一轮的 Usage 广播
            None => {
                let Some(db) = self.deps.db.as_ref() else {
                    return Err(format!("agent {agent_id} 已休眠，且无持久层可写入设置"));
                };
                let mut settings = crate::repo::agent_repo::get_record(db, agent_id)
                    .map(|record| record.settings)
                    .ok_or_else(|| format!("agent {agent_id} 缺少登记设置"))?;
                update(&mut settings);
                crate::repo::agent_repo::set_settings(db, agent_id, &settings)?;
                // 休眠成员也要进表：唤醒前路由与投影按 id 读它
                self.remember_settings(agent_id, &settings);
                Ok(None)
            }
        }
    }

    /// 换模型后的额度推进与广播：运行时锁内只取「额度 + 上下文句柄」即放锁，
    /// 锁外 set_budget，最后短暂持运行时锁推进代数并同步广播。上下文管理器可能
    /// 正被组装持锁等模型，运行时锁绝不在那次 await 里被占着，否则 deliver /
    /// abort / 通知注入全被堵住
    async fn publish_context_budget(runtime: &Arc<Mutex<AgentRuntime>>) {
        let target = {
            let rt = runtime.lock().await;
            rt.pending_context_budget()
        };
        let Some((budget, context)) = target else {
            tracing::debug!("换模型后路由不到新窗口：额度不推进，原因由下一轮开头那条失败给出");
            return;
        };
        context.set_budget(budget).await;
        runtime.lock().await.announce_context_changed();
    }

    // ─── 会话级档位 ─────────────────────────────

    /// 会话级思考档位，落库（重启后保持）；None = 跟随下层（模型 > 端点 > 全局）。
    /// 下一轮生效。名册行带的就是这一档的合流结果：推一次元数据，界面跟着变
    pub async fn set_thinking(&self, thinking: Option<ThinkingLevel>) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能切换思考档位".to_string())?;
        let _settings = self.settings_write.lock().await;
        let key = main_agent_key(&self.id);
        let old_settings = self
            .settings_of(&key)
            .ok_or_else(|| "会话缺少主 agent 设置".to_string())?;
        let mut new_settings = old_settings.clone();
        new_settings.thinking = thinking;
        if let Err(error) = self.persist_main_settings(&new_settings) {
            self.remember_settings(&key, &old_settings);
            return Err(error);
        }
        self.remember_settings(&main_agent_key(&self.id), &new_settings);
        self.signal_metadata();
        Ok(())
    }

    // ─── 可选来源开关 ──────────────────────────

    /// 启用或禁用一个可选来源。开关是注册表里按本会话作用域记的状态（会话里每个
    /// agent 的下一步都按它解析，别的会话不受影响）：这里拨注册表，并记进这个 agent
    /// 的设置（重启后出生时再把设置里的开关推进注册表）。本 Step 已冻结的工具集
    /// 不变，下一个 Step 重新解析。
    /// agent_id 只决定按谁的名单与预算校验：出生名单点了这个来源的 agent 不许关——
    /// 关掉开关也不会把它从名单里拿掉，报错说清楚而不是假装关了
    pub async fn set_source_enabled(
        &self,
        agent_id: &str,
        source_id: &str,
        enabled: bool,
    ) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能调整来源".to_string())?;
        let _settings = self.settings_write.lock().await;
        let runtime = if agent_id == MAIN_AGENT_ID {
            self.runtime()
        } else {
            let entry = self
                .sub_agents
                .get(agent_id)
                .map(|entry| entry.value().clone())
                .ok_or_else(|| format!("agent {agent_id} 不存在"))?;
            entry
                .lock()
                .await
                .runtime
                .clone()
                .ok_or_else(|| format!("agent {agent_id} 当前没有运行时"))?
        };

        if crate::agent::tools::is_core_source(source_id) {
            return Err(format!("来源 {source_id} 是核心能力，不能禁用"));
        }

        // 锁纪律（同 agent_snapshot / clear）：rt 锁内只取快照（设置与出生名单），
        // cm 锁单独拿——压缩在 cm 锁内跨网络 await（最长 120s），嵌套持 rt 锁
        // 等 cm 会把 deliver / abort / 通知注入一起拖住
        let (old_settings, allowed, denied, tool_schema_budget_tokens) = {
            let _rt = runtime.lock().await;
            (
                self.settings_of(agent_id).unwrap_or_default(),
                _rt.allowed_tools.clone(),
                _rt.denied_tools.clone(),
                _rt.tool_schema_budget_tokens,
            )
        };
        // 预算是出生档案里的那一个数：开关本身不动它，解析前后同一份
        let budget = tool_schema_budget_tokens;

        // 解析与校验都在锁外；主 agent 的关联键是空串
        let agent_key = if agent_id == MAIN_AGENT_ID {
            String::new()
        } else {
            agent_id.to_string()
        };
        let current = AgentToolSet::resolve(
            &self.deps.tools,
            allowed.as_deref(),
            &denied,
            &self.id,
            &agent_key,
            budget,
        );
        if !current.discoverable_source_ids().contains(source_id) {
            return Err(format!("来源 {source_id} 对当前 Agent 不可见"));
        }
        // 出生名单点名的来源关不掉：解析时候选资格来自名单，不来自开关
        let named_by_list = allowed.as_deref().is_some_and(|names| {
            names.iter().any(|name| {
                self.deps.tools.get(name).is_some_and(|entry| {
                    entry
                        .source
                        .as_ref()
                        .is_some_and(|source| source.as_str() == source_id)
                })
            })
        });
        if !enabled && named_by_list {
            return Err(format!(
                "来源 {source_id} 由这个 agent 的出生名单点名；关掉开关也不会把它从名单里拿掉"
            ));
        }

        // 先拨开关再按新状态解析：启用后装不下（整组推迟）就拨回去，报错
        self.deps
            .tools
            .set_source_enabled(&self.id, source_id, enabled);
        let next = AgentToolSet::resolve(
            &self.deps.tools,
            allowed.as_deref(),
            &denied,
            &self.id,
            &agent_key,
            budget,
        );
        if enabled && next.deferred_source_ids().iter().any(|id| id == source_id) {
            self.deps
                .tools
                .set_source_enabled(&self.id, source_id, false);
            return Err(format!(
                "启用来源 {source_id} 会超过工具 schema 预算；请先禁用其他可选来源"
            ));
        }

        let mut new_settings = old_settings.clone();
        new_settings
            .enabled_sources
            .retain(|current| current != source_id);
        if enabled {
            new_settings.enabled_sources.push(source_id.to_string());
        }
        if let Err(error) = self.persist_agent_settings(agent_id, &new_settings) {
            self.deps
                .tools
                .set_source_enabled(&self.id, source_id, !enabled);
            return Err(error);
        }
        self.remember_settings(agent_id, &new_settings);
        Ok(())
    }

    // ─── 落库 ───────────────────────────────────

    /// 把一份设置写进活的逐 agent 设置表（ConfigSelector 与会话共用这张表）
    fn remember_settings(&self, agent_id: &str, settings: &SessionAgentSettings) {
        self.agent_settings
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.to_string(), settings.clone());
    }

    fn persist_main_settings(&self, settings: &SessionAgentSettings) -> Result<(), String> {
        let Some(db) = self.deps.db.as_ref() else {
            return Ok(());
        };
        crate::repo::agent_repo::set_settings(db, &main_agent_key(&self.id), settings)
    }

    fn persist_agent_settings(
        &self,
        agent_id: &str,
        settings: &SessionAgentSettings,
    ) -> Result<(), String> {
        let Some(db) = self.deps.db.as_ref() else {
            return Ok(());
        };
        let key = if agent_id == MAIN_AGENT_ID {
            main_agent_key(&self.id)
        } else {
            agent_id.to_string()
        };
        crate::repo::agent_repo::set_settings(db, &key, settings)
    }

    // ─── 配置派生 ───────────────────────────────

    /// 从登记行派生文件夹归属：全局助手不归文件夹（None），
    /// 其余取规范化后的 working_dir（空串视为无归属）。
    ///
    /// 这是本条规则唯一的推导处，且只在两个时刻用：建行时（repo/session_repo/recovery.rs
    /// 的 materialize）与装载时行缺失的兜底。写进 sessions.folder 之后那一行就是权威，
    /// 内存里的 Session.folder 是它的副本；出生事实里的 working_dir 不回填——
    /// 它出生时定下，不存在「后来改了」
    pub(crate) fn derive_folder(record: &AgentRecord) -> Option<String> {
        crate::repo::session_repo::folder_of(record)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::agent::config::{AgentRecord, SessionAgentSettings};
    use crate::agent::sessions::registry::SessionRegistry;
    use crate::agent::sessions::settings::SessionSettings;
    use crate::repo::agent_repo::main_agent_key;
    use tokio::sync::{Mutex, Semaphore};
    use wem_agent_core::agent::message::AgentMessage;
    use wem_agent_core::agent::runtime::{
        Agent, AgentProfile, AssembleRequest, Assembled, AssemblyMode, CompactMode, ComponentSet,
        ContextHandle, ContextManager, ContextManagerConfig, ContextManagerFactory,
        ContextManagerInit, ContextReport, ContextShared, TaggedMessage,
    };
    use wem_agent_core::model::ModelApi;
    use wem_agent_core::model::ThinkingLevel::High;
    use wem_agent_core::model::vocabulary::Usage;

    use crate::agent::catalog::Catalog;
    use crate::agent::catalog::declaration::{EndpointInfo, test_model};
    use crate::agent::catalog::snapshot::CatalogSnapshot;
    use wem_provider::EndpointConfig;

    /// 上下文管理器替身：set_budget 进闸门等放行，其余面不被这组用例调用
    struct GatedBudgetContext {
        entered: Arc<Semaphore>,
        release: Arc<Semaphore>,
    }

    struct GatedBudgetFactory {
        entered: Arc<Semaphore>,
        release: Arc<Semaphore>,
    }

    impl ContextManagerFactory for GatedBudgetFactory {
        fn create(&self, _init: ContextManagerInit, _shared: ContextShared) -> ContextHandle {
            Arc::new(GatedBudgetContext {
                entered: self.entered.clone(),
                release: self.release.clone(),
            })
        }
    }

    #[async_trait::async_trait]
    impl ContextManager for GatedBudgetContext {
        async fn append(&self, _messages: Vec<AgentMessage>) {}
        async fn replace_all(&self, _messages: Vec<AgentMessage>) {}
        async fn messages(&self) -> Vec<AgentMessage> {
            Vec::new()
        }
        async fn tagged(&self, _kind: Option<&str>, _key: Option<&str>) -> Vec<TaggedMessage> {
            Vec::new()
        }
        async fn clear(&self) {}
        async fn assemble(
            &self,
            _req: AssembleRequest,
            _mode: AssemblyMode,
        ) -> Result<Assembled, String> {
            Err("测试替身不组装".to_string())
        }
        async fn compact(
            &self,
            _mode: CompactMode,
            _run_api: Arc<dyn ModelApi>,
        ) -> Result<bool, String> {
            Ok(false)
        }
        async fn reconfigure(&self, _config: ContextManagerConfig) {}
        async fn set_budget(&self, _context_budget_tokens: u32) {
            self.entered.add_permits(1);
            self.release
                .acquire()
                .await
                .expect("测试闸门不会关闭")
                .forget();
        }
        async fn record_usage(&self, _usage: Usage) {}
        async fn report(&self) -> ContextReport {
            unimplemented!("测试替身不读报告")
        }
    }

    /// 两个注册模型（mock-main / mock-sub）的会话表与内存库
    fn two_model_registry() -> (
        Arc<SessionRegistry>,
        crate::repo::Db,
        tempfile::TempDir,
        String,
    ) {
        let registry = Catalog::from_endpoints(vec![(
            EndpointConfig::default(),
            EndpointInfo {
                models: vec![test_model("mock-main", None), test_model("mock-sub", None)],
                ..EndpointInfo::blank("GLM")
            },
        )])
        .expect("测试注册表");
        let db = crate::repo::init_memory_db();
        let data_root = tempfile::tempdir().unwrap();
        let mgr = Arc::new(SessionRegistry::with_db(
            db.clone(),
            CatalogSnapshot {
                catalog: registry,
                ..Default::default()
            },
            SessionSettings::default(),
            crate::agent::tools::ToolRegistry::new(),
            data_root.path(),
            &data_root.path().join("assistant"),
        ));
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        (mgr, db, data_root, id)
    }

    #[tokio::test]
    async fn source_set_enabled_updates_the_next_tool_surface() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        crate::tests::install_optional_source(&mgr.tool_registry(), "demo", "mcp__demo__probe");
        let id = mgr.create_session(AgentRecord::default()).unwrap();
        let session = mgr.get_session(&id).unwrap();

        session
            .set_source_enabled("main", "mcp:demo", true)
            .await
            .unwrap();
        let view = session.context_view("main").await.unwrap();
        let tool_names = view
            .context
            .tool_set
            .defs()
            .iter()
            .map(|tool| tool.name.as_str())
            .collect::<Vec<_>>();
        assert!(tool_names.contains(&"mcp__demo__probe"), "{tool_names:?}");

        session
            .set_source_enabled("main", "mcp:demo", false)
            .await
            .unwrap();
        assert!(
            !mgr.get_session(&id)
                .unwrap()
                .settings_of(&crate::repo::agent_repo::main_agent_key(&id))
                .expect("主 agent 设置在表里")
                .enabled_sources
                .contains(&"mcp:demo".to_string())
        );
    }

    #[tokio::test]
    async fn source_set_enabled_rejects_core_and_schema_overflow() {
        let (mgr, _data_root) = crate::tests::registry_with_db(SessionSettings {
            tool_schema_budget_tokens: 1,
            ..SessionSettings::default()
        });
        crate::tests::install_optional_source(&mgr.tool_registry(), "demo", "mcp__demo__probe");
        let id = mgr.create_session(AgentRecord::default()).unwrap();
        let session = mgr.get_session(&id).unwrap();

        let core = session
            .set_source_enabled("main", "builtin:filesystem", false)
            .await
            .unwrap_err();
        assert!(core.contains("核心能力"));

        let overflow = session
            .set_source_enabled("main", "mcp:demo", true)
            .await
            .unwrap_err();
        assert!(overflow.contains("schema 预算"));
    }

    /// 来源开关按作用域（会话）记：A 会话里开了 demo，B 会话的下一步照旧不进它；
    /// 开关记在各自会话的设置里，互不串
    #[tokio::test]
    async fn a_source_enabled_in_one_session_does_not_leak_into_another() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        crate::tests::install_optional_source(&mgr.tool_registry(), "demo", "mcp__demo__probe");
        let a = mgr.create_session(AgentRecord::default()).unwrap();
        let b = mgr.create_session(AgentRecord::default()).unwrap();
        let session_a = mgr.get_session(&a).unwrap();
        let session_b = mgr.get_session(&b).unwrap();

        session_a
            .set_source_enabled("main", "mcp:demo", true)
            .await
            .unwrap();

        async fn names_of(session: &super::Session) -> Vec<String> {
            session
                .context_view("main")
                .await
                .unwrap()
                .context
                .tool_set
                .defs()
                .iter()
                .map(|def| def.name.clone())
                .collect()
        }
        assert!(
            names_of(&session_a)
                .await
                .contains(&"mcp__demo__probe".to_string())
        );
        assert!(
            !names_of(&session_b)
                .await
                .contains(&"mcp__demo__probe".to_string()),
            "A 会话开的开关不能替 B 会话打开"
        );
        assert!(
            mgr.get_session(&b)
                .unwrap()
                .settings_of(&main_agent_key(&b))
                .unwrap()
                .enabled_sources
                .is_empty(),
            "B 会话的设置里也没记它"
        );
    }

    #[tokio::test]
    async fn settings_update_changes_agent_state_without_writing_dialogue_log() {
        let db = crate::repo::init_memory_db();
        let data_root = tempfile::tempdir().unwrap();
        let mgr = SessionRegistry::with_db(
            db.clone(),
            CatalogSnapshot::default(),
            SessionSettings::default(),
            crate::agent::tools::ToolRegistry::new(),
            data_root.path(),
            &data_root.path().join("assistant"),
        );
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        mgr.set_session_thinking(&id, Some(High)).await.unwrap();

        let session = mgr.get_session(&id).unwrap();
        assert!(
            session
                .agent_message_log()
                .effective_messages()
                .unwrap()
                .is_empty()
        );
        let settings = crate::repo::agent_repo::get_record(&db, &main_agent_key(&id))
            .unwrap()
            .settings;
        // 设置经 JSON 落库再读回：档位是枚举，存的就是线上名
        assert_eq!(settings.thinking, Some(High));
    }

    /// 切模型收带端点前缀的选择串（清单里的那一条），会话设置里落的仍是裸模型名
    #[tokio::test]
    async fn prefixed_model_selection_is_stored_as_the_bare_model_name() {
        use crate::agent::catalog::Catalog;
        use crate::agent::catalog::declaration::{EndpointInfo, test_model};
        use wem_provider::EndpointConfig;

        let registry = Catalog::from_endpoints(vec![(
            EndpointConfig::default(),
            EndpointInfo {
                models: vec![test_model("glm-5.3", None)],
                ..EndpointInfo::blank("GLM")
            },
        )])
        .expect("测试注册表");
        let db = crate::repo::init_memory_db();
        let data_root = tempfile::tempdir().unwrap();
        let mgr = SessionRegistry::with_db(
            db.clone(),
            CatalogSnapshot {
                catalog: registry,
                ..Default::default()
            },
            SessionSettings::default(),
            crate::agent::tools::ToolRegistry::new(),
            data_root.path(),
            &data_root.path().join("assistant"),
        );
        let id = mgr
            .create_session(AgentRecord {
                settings: SessionAgentSettings {
                    model: "glm-5.3".into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .unwrap();
        let session = mgr.get_session(&id).unwrap();

        session
            .set_agent_model(None, "GLM/glm-5.3".into())
            .await
            .expect("带端点前缀的选择串应被接受");

        let settings = crate::repo::agent_repo::get_record(&db, &main_agent_key(&id))
            .unwrap()
            .settings;
        assert_eq!(settings.model, "glm-5.3", "会话设置里存裸模型名");
    }

    /// 未注册的模型当场拒绝，报错就是目录那一句：点名请求的模型，并列出可用的
    /// 模型——这里不另写一句
    #[tokio::test]
    async fn an_unregistered_model_is_refused_with_the_catalog_hint() {
        use crate::agent::catalog::Catalog;
        use crate::agent::catalog::declaration::{EndpointInfo, test_model};
        use wem_provider::EndpointConfig;

        let registry = Catalog::from_endpoints(vec![(
            EndpointConfig::default(),
            EndpointInfo {
                models: vec![test_model("glm-5.3", None)],
                ..EndpointInfo::blank("GLM")
            },
        )])
        .expect("测试注册表");
        let db = crate::repo::init_memory_db();
        let data_root = tempfile::tempdir().unwrap();
        let mgr = SessionRegistry::with_db(
            db,
            CatalogSnapshot {
                catalog: registry,
                ..Default::default()
            },
            SessionSettings::default(),
            crate::agent::tools::ToolRegistry::new(),
            data_root.path(),
            &data_root.path().join("assistant"),
        );
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        let session = mgr.get_session(&id).unwrap();

        let error = session
            .set_agent_model(None, "ghost".into())
            .await
            .expect_err("未注册的模型要拒");

        assert!(error.contains("ghost"), "要点名请求的模型：{error}");
        assert!(error.contains("glm-5.3"), "要列出可用的模型：{error}");
    }

    /// 两个并发 configure 各改一项：读改写串行后两项都在，活设置表与登记行是同一份。
    /// 休眠成员走登记行那条路（没有运行时，不起轮，直接压 DB 的读改写窗口）
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_configures_keep_both_settings_in_memory_and_db() {
        let (mgr, db, _data_root, id) = two_model_registry();
        let session = mgr.get_session(&id).unwrap();
        crate::repo::agent_repo::start_sub_agent(
            &db,
            crate::repo::agent_repo::SubAgentStart {
                id: "sub-x",
                origin_session: &id,
                name: "worker",
                summary: "调研",
                record: &AgentRecord::default(),
                initial_messages: &[],
                started_at: "2026-01-01T00:00:00Z",
            },
        )
        .expect("登记成员行");
        session.sub_agents.insert(
            "sub-x".into(),
            Arc::new(Mutex::new(
                crate::agent::sessions::session::state::AgentEntry {
                    runtime: None,
                    name: "worker".into(),
                    summary: "调研".into(),
                    event_tx: session.new_member_stream("sub-x"),
                    last_active: std::time::Instant::now(),
                    observer_cancel: None,
                    transition: None,
                    pending_standby: false,
                },
            )),
        );
        let initial = SessionAgentSettings {
            model: "mock-sub".into(),
            ..Default::default()
        };
        session.remember_settings("sub-x", &initial);
        crate::repo::agent_repo::set_settings(&db, "sub-x", &initial).unwrap();

        for round in 0..40 {
            let model = if round % 2 == 0 {
                "mock-main"
            } else {
                "mock-sub"
            };
            let thinking = if round % 2 == 0 {
                wem_agent_core::model::ThinkingLevel::High
            } else {
                wem_agent_core::model::ThinkingLevel::Low
            };
            let model_session = session.clone();
            let thinking_session = session.clone();
            let model_task = tokio::spawn(async move {
                model_session
                    .configure_sub_agent("worker", Some(model.to_string()), None)
                    .await
            });
            let thinking_task = tokio::spawn(async move {
                thinking_session
                    .configure_sub_agent("worker", None, Some(thinking))
                    .await
            });
            let (model_result, thinking_result) = tokio::join!(model_task, thinking_task);
            model_result.expect("改模型任务没 panic").expect("改模型");
            thinking_result
                .expect("改思考档任务没 panic")
                .expect("改思考档");
            let memory = session.settings_of("sub-x").expect("活设置表有成员");
            let stored = crate::repo::agent_repo::get_record(&db, "sub-x")
                .expect("登记行在")
                .settings;
            assert_eq!(memory, stored, "第 {round} 轮：活设置表与登记行分叉");
            assert_eq!(memory.model, model, "第 {round} 轮的模型丢了");
            assert_eq!(memory.thinking, Some(thinking), "第 {round} 轮的思考档丢了");
        }
    }

    /// configure 目标成员的上下文管理器正卡在 set_budget 闸门上时，运行时锁已经放开：
    /// 成员的投递能照常拿到运行时入队；放行闸门后 configure 才完成并广播
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn configure_waiting_on_context_manager_does_not_block_member_delivery() {
        let (mgr, db, data_root, id) = two_model_registry();
        let session = mgr.get_session(&id).unwrap();
        let initial = SessionAgentSettings {
            model: "mock-sub".into(),
            ..Default::default()
        };
        let record = AgentRecord {
            settings: initial.clone(),
            ..Default::default()
        };
        crate::repo::agent_repo::start_sub_agent(
            &db,
            crate::repo::agent_repo::SubAgentStart {
                id: "sub-x",
                origin_session: &id,
                name: "worker",
                summary: "调研",
                record: &record,
                initial_messages: &[],
                started_at: "2026-01-01T00:00:00Z",
            },
        )
        .expect("登记成员行");
        session.remember_settings("sub-x", &initial);

        let entered = Arc::new(Semaphore::new(0));
        let release = Arc::new(Semaphore::new(0));
        let member_stream = session.new_member_stream("sub-x");
        let mut components = ComponentSet::new(
            Arc::new(crate::agent::sessions::model_selector::ConfigSelector::new(
                session.deps.catalog.clone(),
                session.agent_settings.clone(),
                main_agent_key(&id),
            )),
            Arc::new(GatedBudgetFactory {
                entered: entered.clone(),
                release: release.clone(),
            }),
            session.deps.prompt.clone(),
        );
        components.sink = Arc::new(member_stream.clone());
        let agent = Agent::assemble(
            components,
            AgentProfile {
                id: "sub-x".into(),
                agent_id: Some("sub-x".into()),
                scope_id: id.clone(),
                working_dir: data_root.path().to_path_buf(),
                budget_tokens: None,
                context_max_tokens: None,
                allowed_tools: None,
                denied_tools: Vec::new(),
                system_prompt_override: None,
                tool_schema_budget_tokens: 0,
                user_context: Default::default(),
                initial_context: Vec::new(),
                scope_cancel: session.session_cancel.clone(),
            },
        );
        let runtime = agent.runtime().clone();
        runtime
            .lock()
            .await
            .set_state(wem_agent_core::agent::runtime::AgentRunState::Running);
        let context_runtime = runtime.clone();
        session.sub_agents.insert(
            "sub-x".into(),
            Arc::new(Mutex::new(
                crate::agent::sessions::session::state::AgentEntry {
                    runtime: Some(runtime),
                    name: "worker".into(),
                    summary: "调研".into(),
                    event_tx: member_stream,
                    last_active: std::time::Instant::now(),
                    observer_cancel: None,
                    transition: None,
                    pending_standby: false,
                },
            )),
        );

        let configure_session = session.clone();
        let configure_task = tokio::spawn(async move {
            configure_session
                .configure_sub_agent("worker", Some("mock-main".into()), None)
                .await
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), entered.acquire())
            .await
            .expect("configure 应在时限内走到 set_budget 的闸门")
            .expect("闸门不会关闭")
            .forget();

        let delivery = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            session.send_to_sub_agent("sub-x", "接着说"),
        )
        .await;
        assert!(
            !configure_task.is_finished(),
            "闸门没放行，configure 应还卡在 set_budget"
        );
        release.add_permits(1);
        let configured = configure_task.await.expect("configure 任务没 panic");
        assert!(
            delivery.is_ok(),
            "configure 等上下文管理器时不能堵住成员投递"
        );
        delivery.unwrap().expect("投递应成功");
        configured.expect("改模型应成功");
        assert_eq!(
            context_runtime.lock().await.context_generation,
            1,
            "放行后 configure 应推进一次上下文代数并广播"
        );
    }
}
