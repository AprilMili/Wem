//! 会话级设置的落库：模型、思考档位、来源开关与持久化。出生事实不在这里改——
//! 它出生时定下，运行中不动
//!
//! 变化的理由：可调的旋钮会变（模型、思考档位、可选来源）；落库纪律不变——
//! 运行时锁只包住「读旧值 + 写新值」，持久层 IO 在锁外，失败再取锁回滚。

use wem_agent_core::agent::tools::AgentToolSet;
use wem_agent_core::model::ThinkingLevel;

use crate::agent::config::{AgentRecord, SessionAgentSettings};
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
        self.runtime().lock().await.announce_context_budget().await;
        Ok(())
    }

    /// 子 agent 的模型切换：有运行时改内存设置并落库（失败回滚）；休眠成员
    ///（runtime 已销毁）直接写库，唤醒时按库里那份设置重建运行时
    async fn set_sub_model(&self, agent_id: &str, model: String) -> Result<(), String> {
        let entry = self
            .sub_agents
            .get(agent_id)
            .map(|entry| entry.value().clone())
            .ok_or_else(|| format!("agent {agent_id} 不存在"))?;
        let runtime = entry.lock().await.runtime.clone();
        match runtime {
            // 锁纪律（同 set_source_enabled）：rt 锁只包住「读旧值 + 写新值」，
            // 落库在锁外——持久层 IO 不占运行时锁，失败再取锁回滚
            Some(runtime) => {
                let old_settings = self
                    .settings_of(agent_id)
                    .ok_or_else(|| format!("agent {agent_id} 缺少登记设置"))?;
                let mut new_settings = old_settings.clone();
                new_settings.model = model;
                if let Err(error) = self.persist_agent_settings(agent_id, &new_settings) {
                    self.remember_settings(agent_id, &old_settings);
                    return Err(error);
                }
                self.remember_settings(agent_id, &new_settings);
                runtime.lock().await.announce_context_budget().await;
                Ok(())
            }
            // 休眠：库里那份设置就是它的全部状态，写进去即等于换了模型。
            // 没有运行时就没有事件流，新预算由唤醒那一轮的 Usage 广播
            None => {
                let Some(db) = self.deps.db.as_ref() else {
                    return Err(format!("agent {agent_id} 已休眠，且无持久层可写入模型"));
                };
                let mut settings = crate::repo::agent_repo::get_record(db, agent_id)
                    .map(|record| record.settings)
                    .ok_or_else(|| format!("agent {agent_id} 缺少登记设置"))?;
                settings.model = model;
                crate::repo::agent_repo::set_settings(db, agent_id, &settings)?;
                // 休眠成员也要进表：唤醒前路由与投影按 id 读它
                self.remember_settings(agent_id, &settings);
                Ok(())
            }
        }
    }

    // ─── 会话级档位 ─────────────────────────────

    /// 会话级思考档位，落库（重启后保持）；None = 跟随下层（模型 > 端点 > 全局）。
    /// 下一轮生效。名册行带的就是这一档的合流结果：推一次元数据，界面跟着变
    pub async fn set_thinking(&self, thinking: Option<ThinkingLevel>) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能切换思考档位".to_string())?;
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
        // 提交前复核：期间设置被并发改动（set_model / set_thinking 等）
        // 就放弃本次而不是覆盖，调用方带新状态重算
        if self.settings_of(agent_id).unwrap_or_default() != old_settings {
            self.deps
                .tools
                .set_source_enabled(&self.id, source_id, !enabled);
            return Err("设置已并发变更，请重试".to_string());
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
    use crate::agent::config::{AgentRecord, SessionAgentSettings};
    use crate::agent::sessions::registry::SessionRegistry;
    use crate::agent::sessions::settings::SessionSettings;
    use crate::repo::agent_repo::main_agent_key;
    use wem_agent_core::model::ThinkingLevel::High;

    use crate::agent::catalog::snapshot::CatalogSnapshot;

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
}
