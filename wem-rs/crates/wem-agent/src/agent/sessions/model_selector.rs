//! 产品的模型路由：拿模型目录快照加逐 agent 的会话级设置表回答「这一轮用哪个模型」。
//!
//! 目录热重载是整份快照换掉，这里持句柄就够：热重载后下一次问就是新表。

use std::collections::HashMap;
use std::sync::{Arc, LockResult, Mutex, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::agent::catalog::build::resolve_configured;
use crate::agent::catalog::snapshot::{CatalogHandle, CatalogSnapshot, load};
use crate::agent::config::SessionAgentSettings;
use wem_agent_core::agent::runtime::{ModelSelector, ResolveFailure};
use wem_agent_core::model::Model;

/// 上一次给某个 agent 解析出的模型，连同它依据的两样事实（快照与设置）：
/// 两者都没变就复用这个模型对象
struct ResolvedOnce {
    snapshot: Arc<CatalogSnapshot>,
    settings: SessionAgentSettings,
    model: Model,
}

/// 内核的问路口：拿目录快照回答「这一轮用哪个模型」
pub struct ConfigSelector {
    /// 目录快照句柄：模型路由表随整份目录一起换，不另持一份可独立更新的副本
    catalog: CatalogHandle,
    /// 逐 agent 的活设置（主 agent 的键是 main_agent_key(会话 id)）。路由按身份回答
    /// 「这一轮用哪个模型」时读它；会话侧与这张表是同一份 Arc
    settings: AgentSettingsTable,
    /// 主 agent 在表里的键（业务约定：main_agent_key(会话 id)）。内核传空串
    /// 表示「主 agent」，这里换成表里的键
    main_key: String,
    /// 上一次的解析结果。内核每个 step 边界都会问一次：快照没换、配置没变就把
    /// 同一个模型对象还回去——每次重解析都会现造一份协议适配器（新的 HTTP
    /// 客户端，丢掉连接复用），没变的步骤不该付这份代价
    resolved: Mutex<HashMap<String, ResolvedOnce>>,
}

/// 逐 agent 的活设置表：会话创建/派发时写入，`/model`（含思考档）与设置
/// 更新处改写；路由与界面投影都读它。会话与路由器共享同一份
#[derive(Clone, Default)]
pub struct AgentSettingsTable(Arc<RwLock<HashMap<String, SessionAgentSettings>>>);

impl AgentSettingsTable {
    /// 空表（装配点建会话时调用一次，之后与 Session 共享同一份）
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn read(&self) -> LockResult<RwLockReadGuard<'_, HashMap<String, SessionAgentSettings>>> {
        self.0.read()
    }

    pub fn write(&self) -> LockResult<RwLockWriteGuard<'_, HashMap<String, SessionAgentSettings>>> {
        self.0.write()
    }
}

impl ConfigSelector {
    pub fn new(catalog: CatalogHandle, settings: AgentSettingsTable, main_key: String) -> Self {
        Self {
            catalog,
            settings,
            main_key,
            resolved: Mutex::new(HashMap::new()),
        }
    }

    /// 某个 agent 的当前设置（None = 表里没有：调用方按「空设置」处理）
    pub fn settings_of(&self, agent_id: &str) -> Option<SessionAgentSettings> {
        self.settings
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(agent_id)
            .cloned()
    }
}

impl ModelSelector for ConfigSelector {
    fn resolve(&self, agent_id: &str) -> Result<Model, ResolveFailure> {
        let key = if agent_id.is_empty() {
            self.main_key.as_str()
        } else {
            agent_id
        };
        let settings = self.settings_of(key).unwrap_or_default();
        let snapshot = load(&self.catalog);
        {
            let resolved = self.resolved.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(cached) = resolved.get(key)
                && Arc::ptr_eq(&cached.snapshot, &snapshot)
                && cached.settings == settings
            {
                return Ok(cached.model.clone());
            }
        }
        let model = resolve_configured(&settings, &snapshot.catalog, key)?;
        self.resolved
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                key.to_string(),
                ResolvedOnce {
                    snapshot,
                    settings,
                    model: model.clone(),
                },
            );
        Ok(model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::catalog::build_catalog;
    use crate::agent::catalog::declaration::{EndpointInfo, test_model};
    use crate::agent::catalog::model_settings::{ModelSettings, RouteConfig};
    use crate::agent::catalog::snapshot::{CatalogSnapshot, handle, replace};
    use wem_provider::ModelApiKind;

    /// 换「走哪家供应商」只换下一轮交回的那个对象：目录（热重载整份快照换掉）
    /// 改完，同一个 agent 的下一轮 resolve 拿到的是另一个模型——内核一行不动
    #[test]
    fn switching_the_catalog_hands_the_next_turn_another_model() {
        let endpoint = |id: &str, base_url: &str, model: &str| EndpointInfo {
            id: id.into(),
            name: id.into(),
            base_url: base_url.into(),
            protocol: ModelApiKind::Chat,
            models: vec![test_model(model, None)],
            ..EndpointInfo::blank(id)
        };
        let catalog = |provider: Option<&str>| -> Result<CatalogSnapshot, String> {
            let mut settings = ModelSettings::default();
            settings.model = provider.map(str::to_string).unwrap_or_default();
            // 具名路由 auto：包住这两家（顺序 = 试的顺序）
            settings.routes.insert(
                "auto".to_string(),
                RouteConfig {
                    endpoints: vec!["openai".to_string(), "gateway".to_string()],
                },
            );
            settings.endpoints = vec![
                endpoint("openai", "https://api.openai.com", "gpt-x"),
                endpoint("gateway", "https://gateway.invalid", "gw-model"),
            ];
            Ok(CatalogSnapshot {
                catalog: build_catalog(&settings)?,
                ..CatalogSnapshot::default()
            })
        };
        let loaded = |provider: Option<&str>| catalog(provider).expect("装配测试用的模型目录");
        let settings = AgentSettingsTable::empty();
        settings.write().unwrap_or_else(|e| e.into_inner()).insert(
            "main-s1".to_string(),
            SessionAgentSettings {
                // 空模型 = 用这一版的默认选择（热重载换的正是它）；点名了模型才会盖过它
                model: String::new(),
                ..Default::default()
            },
        );
        let catalog_handle = handle(loaded(Some("auto/gpt-x")));
        let selector = ConfigSelector::new(catalog_handle.clone(), settings, "main-s1".to_string());
        let name_of = |selector: &ConfigSelector| {
            selector
                .resolve("")
                .unwrap_or_else(|failure| panic!("路由应成功：{}", failure.message))
                .name
        };

        assert_eq!(name_of(&selector), "gpt-x", "认路由名，交回这一轮的模型");
        // 热重载 = 整份快照换掉：下一轮换成指定的那一家
        replace(&catalog_handle, loaded(Some("openai/gpt-x")));
        assert_eq!(name_of(&selector), "gpt-x");
        // 点名端点 + 它声明的模型：固定那一家
        replace(&catalog_handle, loaded(Some("gateway/gw-model")));
        assert_eq!(name_of(&selector), "gw-model", "热重载后换的是另一个模型");
        // 点名的端点没声明选中的模型：注册时就点名（热重载拒收、旧快照留着），不静默换别家
        let error = match catalog(Some("gateway/gpt-x")) {
            Ok(_) => panic!("点名的端点没声明选中的模型应在注册时被拒"),
            Err(error) => error,
        };
        assert!(error.contains("gateway"), "{error}");
        assert!(error.contains("gpt-x"), "{error}");
        // 不点名端点时由模型名找到声明它的端点
        replace(&catalog_handle, loaded(None));
        assert_eq!(name_of(&selector), "gpt-x");
    }

    /// 内核每个 Step 边界都会问一次：快照与设置都没变时拿回同一个接口对象
    ///（不重建 HTTP 客户端）；换快照或改设置才重新解析
    #[test]
    fn an_unchanged_resolution_reuses_the_same_model_object() {
        let catalog = |model: &str| {
            let mut settings = ModelSettings::default();
            settings.endpoints = vec![EndpointInfo {
                id: "openai".into(),
                name: "openai".into(),
                base_url: "https://api.openai.com".into(),
                protocol: ModelApiKind::Chat,
                models: vec![test_model(model, None)],
                ..EndpointInfo::blank("openai")
            }];
            CatalogSnapshot {
                catalog: build_catalog(&settings).expect("装配测试用的模型目录"),
                ..CatalogSnapshot::default()
            }
        };
        let settings = AgentSettingsTable::empty();
        settings.write().unwrap_or_else(|e| e.into_inner()).insert(
            "main-s1".to_string(),
            SessionAgentSettings {
                model: "openai/gpt-x".to_string(),
                ..Default::default()
            },
        );
        let catalog_handle = handle(catalog("gpt-x"));
        let selector = ConfigSelector::new(
            catalog_handle.clone(),
            settings.clone(),
            "main-s1".to_string(),
        );

        let resolved = |selector: &ConfigSelector, what: &str| {
            selector
                .resolve("")
                .unwrap_or_else(|failure| panic!("{what}应成功：{}", failure.message))
        };
        let first = resolved(&selector, "首次解析");
        let again = resolved(&selector, "没变时再解析");
        assert!(
            Arc::ptr_eq(&first.api, &again.api),
            "快照与配置都没变时应复用同一个接口对象"
        );
        assert_eq!(first.name, again.name);

        replace(&catalog_handle, catalog("gpt-x"));
        let reloaded = resolved(&selector, "热重载后解析");
        assert!(
            !Arc::ptr_eq(&first.api, &reloaded.api),
            "整份快照换掉后要重新解析"
        );

        settings.write().unwrap_or_else(|e| e.into_inner()).insert(
            "main-s1".to_string(),
            SessionAgentSettings {
                model: "openai/gpt-x".to_string(),
                temperature: Some(0.3),
                ..Default::default()
            },
        );
        let retuned = resolved(&selector, "改设置后解析");
        assert!(
            !Arc::ptr_eq(&reloaded.api, &retuned.api),
            "配置变了要重新解析"
        );
    }
}
