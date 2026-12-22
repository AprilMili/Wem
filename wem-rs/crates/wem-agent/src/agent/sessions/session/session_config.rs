//! 配置落库：模型、思考档位、来源开关与持久化
//!
//! 变化的理由：可调的旋钮会变（模型、思考档位、可选来源）；落库纪律不变——
//! 运行时锁只包住「读旧值 + 写新值」，持久层 IO 在锁外，失败再取锁回滚。

use std::sync::Arc;

use wem_agent_core::model::ThinkingLevel;

use crate::agent::config::AgentConfig;
use crate::agent::sessions::MAIN_AGENT_ID;
use crate::agent::tools::ToolSurface;
use crate::repo::agent_repo::main_agent_key;

use super::state::Session;

impl Session {
    /// 切换模型。agent_id 缺省（或 main）= 主 agent；其余按现有寻址规则
    ///（id 或派发时给的名字）解析成子 agent 成员。
    ///
    /// 生效时机是下一轮：每轮开头的 resolve_turn_model 重新读 config，本轮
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
    /// （配置里留一个解析不了的名字，之后每轮都只是「模型未注册」的失败轮）。
    /// `<端点>/<模型>` 与唯一的裸模型名都认，落回配置的是能唯一指到那个模型的最短
    /// 写法（全目录只一家声明时是裸模型名，多家声明同一模型时是 `<端点>/<模型>`）
    fn registered_model(&self, model: String) -> Result<String, String> {
        let current = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        let registry = &current.catalog;
        let entry = registry.resolve(&model)?;
        Ok(registry.model_reference(entry))
    }

    async fn set_main_model(&self, model: String) -> Result<(), String> {
        let key = main_agent_key(&self.id);
        let old_config = self
            .config_of(&key)
            .ok_or_else(|| "会话缺少主 agent 配置".to_string())?;
        let mut new_config = old_config.clone();
        new_config.model = model;
        if let Err(error) = self.persist_main_config(&new_config) {
            self.remember_config(&key, &old_config);
            return Err(error);
        }
        self.remember_config(&main_agent_key(&self.id), &new_config);
        self.runtime().lock().await.announce_context_budget().await;
        Ok(())
    }

    /// 子 agent 的模型切换：有运行时改内存配置并落库（失败回滚）；休眠成员
    ///（runtime 已销毁）直接写库，唤醒时按库里那份配置重建运行时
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
                let old_config = self
                    .config_of(agent_id)
                    .ok_or_else(|| format!("agent {agent_id} 缺少登记配置"))?;
                let mut new_config = old_config.clone();
                new_config.model = model;
                if let Err(error) = self.persist_agent_config(agent_id, &new_config) {
                    self.remember_config(agent_id, &old_config);
                    return Err(error);
                }
                self.remember_config(agent_id, &new_config);
                runtime.lock().await.announce_context_budget().await;
                Ok(())
            }
            // 休眠：库里那份配置就是它的全部状态，写进去即等于换了模型。
            // 没有运行时就没有事件流，新预算由唤醒那一轮的 Usage 广播
            None => {
                let Some(db) = self.deps.db.as_ref() else {
                    return Err(format!("agent {agent_id} 已休眠，且无持久层可写入模型"));
                };
                let mut config = crate::repo::agent_repo::get_config(db, agent_id)
                    .ok_or_else(|| format!("agent {agent_id} 缺少登记配置"))?;
                config.model = model;
                crate::repo::agent_repo::set_config(db, agent_id, &config)?;
                // 休眠成员也要进表：唤醒前路由与投影按 id 读它
                self.remember_config(agent_id, &config);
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
        let old_config = self
            .config_of(&key)
            .ok_or_else(|| "会话缺少主 agent 配置".to_string())?;
        let mut new_config = old_config.clone();
        new_config.thinking = thinking;
        if let Err(error) = self.persist_main_config(&new_config) {
            self.remember_config(&key, &old_config);
            return Err(error);
        }
        self.remember_config(&main_agent_key(&self.id), &new_config);
        self.signal_metadata();
        Ok(())
    }

    // ─── 可选来源开关 ──────────────────────────

    /// 启用或禁用当前 Agent 的可选来源。配置立即写入 Runtime 与 agents 表，
    /// 但本 Step 已冻结的 ToolSet 不变，下一个 Step 重新解析。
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

        // 锁纪律（同 agent_snapshot / clear）：rt 锁内只取快照，
        // cm 锁单独拿——压缩在 cm 锁内跨网络 await（最长 120s），嵌套持 rt 锁
        // 等 cm 会把 deliver / abort / 通知注入一起拖住
        let old_config = {
            let _rt = runtime.lock().await;
            self.config_of(agent_id).unwrap_or_default()
        };
        let mut new_config = old_config.clone();
        new_config
            .enabled_sources
            .retain(|current| current != source_id);
        if enabled {
            new_config.enabled_sources.push(source_id.to_string());
        }
        // 两份 schema 预算先后取齐：生效策略 = 会话覆盖，没有就用全局默认。
        // 这里不假设 enabled_sources 与预算无关，新旧各算一次
        let global_policy = crate::agent::sessions::settings::load(&self.deps.settings)
            .context_policy
            .clone();
        let budget_of = |policy: &Option<wem_agent_core::agent::runtime::ContextPolicy>| {
            policy
                .clone()
                .unwrap_or_else(|| global_policy.clone())
                .tool_schema_budget_tokens
        };
        let old_budget = budget_of(&old_config.context_policy);
        let new_budget = budget_of(&new_config.context_policy);

        // surface 解析与校验都在锁外
        // 新旧各用一个临时工具面（来源开关就是它读的那份名单）
        let kind = crate::agent::sessions::role_of(agent_id);
        let surface_old = crate::agent::sessions::tool_surface::SessionToolSurface::new(
            Arc::new(std::sync::RwLock::new(old_config.enabled_sources.clone())),
            kind,
        );
        let surface_new = crate::agent::sessions::tool_surface::SessionToolSurface::new(
            Arc::new(std::sync::RwLock::new(new_config.enabled_sources.clone())),
            kind,
        );
        let old_names = surface_old.names(&old_config.allowed_tools, &self.deps.tools);
        let new_names = surface_new.names(&new_config.allowed_tools, &self.deps.tools);
        let current_surface = crate::agent::tools::AgentToolSet::resolve(
            &self.deps.tools,
            &old_names,
            if agent_id == crate::agent::sessions::MAIN_AGENT_ID {
                ""
            } else {
                agent_id
            },
            old_budget,
        );
        if !current_surface
            .discoverable_source_ids()
            .contains(source_id)
        {
            return Err(format!(
                "来源 {source_id} 对当前 Agent 不可见，或已被工具白名单排除"
            ));
        }
        if !enabled && !old_config.allowed_tools.is_empty() {
            return Err(format!(
                "来源 {source_id} 由 allowed_tools 显式启用；调整工具白名单后才会移除"
            ));
        }

        let next_surface = crate::agent::tools::AgentToolSet::resolve(
            &self.deps.tools,
            &new_names,
            if agent_id == crate::agent::sessions::MAIN_AGENT_ID {
                ""
            } else {
                agent_id
            },
            new_budget,
        );
        if enabled
            && next_surface
                .deferred_source_ids()
                .iter()
                .any(|id| id == source_id)
        {
            return Err(format!(
                "启用来源 {source_id} 会超过工具 schema 预算；请先禁用其他可选来源"
            ));
        }

        // 提交前复核：期间配置被并发改动（set_model / set_thinking 等）
        // 就放弃本次而不是覆盖，调用方带新状态重算
        if self.config_of(agent_id).unwrap_or_default() != old_config {
            return Err("配置已并发变更，请重试".to_string());
        }
        self.persist_agent_config(agent_id, &new_config)?;
        self.remember_config(agent_id, &new_config);
        // 工具面读的是这张名单：来源开关在这里生效（下一个 Step 立即看到）
        *self
            .enabled_sources
            .write()
            .unwrap_or_else(|e| e.into_inner()) = new_config.enabled_sources.clone();
        Ok(())
    }

    // ─── 落库 ───────────────────────────────────

    /// 把一份配置写进活的逐 agent 配置表（ConfigSelector 与会话共用这张表）
    fn remember_config(&self, agent_id: &str, config: &AgentConfig) {
        self.configs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.to_string(), config.clone());
    }

    fn persist_main_config(&self, config: &AgentConfig) -> Result<(), String> {
        let Some(db) = self.deps.db.as_ref() else {
            return Ok(());
        };
        crate::repo::agent_repo::set_config(db, &main_agent_key(&self.id), config)
    }

    fn persist_agent_config(&self, agent_id: &str, config: &AgentConfig) -> Result<(), String> {
        let Some(db) = self.deps.db.as_ref() else {
            return Ok(());
        };
        let key = if agent_id == MAIN_AGENT_ID {
            main_agent_key(&self.id)
        } else {
            agent_id.to_string()
        };
        crate::repo::agent_repo::set_config(db, &key, config)
    }

    // ─── 配置派生 ───────────────────────────────

    /// 从配置派生文件夹归属：全局助手不归文件夹（None），
    /// 其余取规范化后的 working_dir（空串视为无归属）。
    ///
    /// 这是本条规则唯一的推导处，且只在两个时刻用：建行时（repo/session_repo/recovery.rs
    /// 的 materialize）与装载时行缺失的兜底。写进 sessions.folder 之后那一行就是权威，
    /// 内存里的 Session.folder 是它的副本；配置后来改了 working_dir 也不回填——
    /// 改 working_dir 不算改会话归属。
    pub(crate) fn derive_folder(config: &AgentConfig) -> Option<String> {
        crate::repo::session_repo::folder_of(config)
    }
}

#[cfg(test)]
mod tests {
    use crate::agent::config::AgentConfig;
    use crate::repo::agent_repo::main_agent_key;
    use wem_agent_core::model::ThinkingLevel::High;

    use crate::agent::catalog::snapshot::CatalogSnapshot;
    use crate::agent::sessions::registry::SessionRegistry;
    use crate::agent::sessions::settings::SessionSettings;

    #[tokio::test]
    async fn source_set_enabled_updates_the_next_tool_surface() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        crate::tests::install_optional_source(&mgr.tool_registry(), "demo", "mcp__demo__probe");
        let id = mgr.create_session(AgentConfig::default()).unwrap();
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
                .config_of(&crate::repo::agent_repo::main_agent_key(&id))
                .expect("主 agent 配置在表里")
                .enabled_sources
                .contains(&"mcp:demo".to_string())
        );
    }

    #[tokio::test]
    async fn source_set_enabled_rejects_core_and_schema_overflow() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        crate::tests::install_optional_source(&mgr.tool_registry(), "demo", "mcp__demo__probe");
        let policy = crate::agent::runtime::ContextPolicy {
            tool_schema_budget_tokens: 1,
            ..Default::default()
        };
        let id = mgr
            .create_session(AgentConfig {
                context_policy: Some(policy),
                ..Default::default()
            })
            .unwrap();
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

    #[tokio::test]
    async fn config_update_changes_agent_state_without_writing_dialogue_log() {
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
            .create_session(AgentConfig::default())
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
        let config = crate::repo::agent_repo::get_config(&db, &main_agent_key(&id)).unwrap();
        // 配置经 JSON 落库再读回：档位是枚举，存的就是线上名
        assert_eq!(config.thinking, Some(High));
    }

    /// 切模型收带端点前缀的选择串（清单里的那一条），会话配置里落的仍是裸模型名
    #[tokio::test]
    async fn prefixed_model_selection_is_stored_as_the_bare_model_name() {
        use crate::agent::catalog::Catalog;
        use crate::agent::catalog::declaration::{EndpointInfo, test_model};
        use wem_agent_core::model::EndpointConfig;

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
            .create_session(AgentConfig {
                model: "glm-5.3".into(),
                ..Default::default()
            })
            .unwrap();
        let session = mgr.get_session(&id).unwrap();

        session
            .set_agent_model(None, "GLM/glm-5.3".into())
            .await
            .expect("带端点前缀的选择串应被接受");

        let config = crate::repo::agent_repo::get_config(&db, &main_agent_key(&id)).unwrap();
        assert_eq!(config.model, "glm-5.3", "会话配置里存裸模型名");
    }

    /// 未注册的模型当场拒绝，报错就是目录那一句：点名请求的模型，并列出可用的
    /// 模型——这里不另写一句
    #[tokio::test]
    async fn an_unregistered_model_is_refused_with_the_catalog_hint() {
        use crate::agent::catalog::Catalog;
        use crate::agent::catalog::declaration::{EndpointInfo, test_model};
        use wem_agent_core::model::EndpointConfig;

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
            .create_session(AgentConfig::default())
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
