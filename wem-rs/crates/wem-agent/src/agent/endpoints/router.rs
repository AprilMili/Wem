//! 产品配置（[agent] 段 + providers 列表）→ 模型注册表。
//!
//! 这是产品侧的编排，不属于 provider 模块：把全局默认与每个服务商的局域
//! 配置合流成 EndpointConfig，交给 ModelApi 构造入口，
//! 再组装成路由表。配置文件的读取与热重载在 daemon 层；
//! provider 模块本身只收合流后的参数，不认识 AgentSettings。

use std::collections::HashMap;
use std::sync::{Arc, LockResult, RwLock, RwLockReadGuard, RwLockWriteGuard};

use crate::agent::endpoints::catalog::Catalog;
use crate::agent::endpoints::declaration::EndpointInfo;
use crate::agent::endpoints::selection::parse_model_selection;
use crate::agent::settings::AgentSettings;

use wem_agent_core::agent::prompt_text::PromptText;
use wem_agent_core::agent::runtime::{ModelRouter, RouteFailure, TurnModel};
use wem_agent_core::model_api::EndpointConfig;

/// 内核的问路口：拿端点注册表回答「这一轮用哪个模型」。
/// 注册表热重载是原地换内容（同一把锁），所以这里持一份 Arc 就够，
/// 热重载后下一次问就是新表
pub struct RegisteredRouter {
    /// 全局配置快照：模型路由表随整份配置一起换，不另持一份可独立更新的副本
    config: crate::agent::sessions::runtime_config::ConfigSnapshot,
    /// 逐 agent 的活配置（主 agent 的键是 MAIN_AGENT_ID）。路由按身份回答
    /// 「这一轮用哪个模型」时读它；会话侧与这张表是同一份 Arc
    configs: AgentConfigTable,
    /// 主 agent 在表里的键（业务约定：main_agent_key(会话 id)）。内核传空串
    /// 表示「主 agent」，这里换成表里的键
    main_key: String,
}

/// 逐 agent 的活配置表：会话创建/派发时写入，`/model`、`/thinking` 与配置
/// 更新处改写；路由与界面投影都读它。会话与路由器共享同一份
#[derive(Clone, Default)]
pub struct AgentConfigTable(Arc<RwLock<HashMap<String, crate::agent::config::AgentConfig>>>);

impl AgentConfigTable {
    /// 空表（装配点建会话时调用一次，之后与 Session 共享同一份）
    pub fn empty() -> Self {
        Self::default()
    }

    pub fn read(
        &self,
    ) -> LockResult<RwLockReadGuard<'_, HashMap<String, crate::agent::config::AgentConfig>>> {
        self.0.read()
    }

    pub fn write(
        &self,
    ) -> LockResult<RwLockWriteGuard<'_, HashMap<String, crate::agent::config::AgentConfig>>> {
        self.0.write()
    }
}

impl RegisteredRouter {
    pub fn new(
        config: crate::agent::sessions::runtime_config::ConfigSnapshot,
        configs: AgentConfigTable,
        main_key: String,
    ) -> Self {
        Self {
            config,
            configs,
            main_key,
        }
    }

    /// 某个 agent 的当前配置（None = 表里没有：调用方按「空配置」处理）
    pub fn config_of(&self, agent_id: &str) -> Option<crate::agent::config::AgentConfig> {
        self.configs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(agent_id)
            .cloned()
    }
}

impl ModelRouter for RegisteredRouter {
    fn resolve(&self, agent_id: &str) -> Result<TurnModel, RouteFailure> {
        let key = if agent_id.is_empty() {
            self.main_key.as_str()
        } else {
            agent_id
        };
        let config = self.config_of(key).unwrap_or_default();
        let current = crate::agent::sessions::runtime_config::load(&self.config);
        let registry = &current.catalog;
        // agent 自己点名的模型：非空按模型名走；空则交给这一版的默认选择（[agent].model）
        let named_model = if config.model.trim().is_empty() {
            registry
                .default_selection()
                .map(|selection| selection.model.clone())
                .unwrap_or_default()
        } else {
            config.model.clone()
        };
        // 窗口/名字都按这个模型查：空模型时它是默认选择的模型（再退默认模型）
        let (requested, _) = registry.resolve_window(&named_model);
        let requested = requested.to_string();
        // 交给 route 的仍是「有没有点名」的原始事实：空 = 走默认选择
        let lookup = if config.model.trim().is_empty() {
            ""
        } else {
            named_model.as_str()
        };
        // 缓存路由 key 用 agent 的键：同一会话（同一 agent）的前缀才可能命中
        match registry.resolve_turn(
            lookup,
            config.temperature,
            config.thinking.as_deref(),
            Some(key),
        ) {
            Ok((endpoint, model, api)) => {
                let Some(capabilities) = registry.capabilities(&model) else {
                    return Err(RouteFailure {
                        message: format!("模型 '{model}' 的能力查不到（登记表不一致）"),
                        requested,
                        capabilities: None,
                    });
                };
                Ok(TurnModel {
                    endpoint,
                    model,
                    api,
                    capabilities,
                })
            }
            Err(message) => Err(RouteFailure {
                capabilities: registry.capabilities(&requested),
                requested,
                message,
            }),
        }
    }

    fn fallback(&self, agent_id: &str) -> Option<TurnModel> {
        let key = if agent_id.is_empty() {
            self.main_key.as_str()
        } else {
            agent_id
        };
        let config = self.config_of(key).unwrap_or_default();
        let fb_model = config.fallback_model.clone()?;
        let current = crate::agent::sessions::runtime_config::load(&self.config);
        let registry = &current.catalog;
        let (fb_model, _) = registry.resolve_window(&fb_model);
        let (endpoint, model, api) = registry
            .resolve_turn(
                &fb_model,
                config.temperature,
                config.thinking.as_deref(),
                Some(key),
            )
            .ok()?;
        let capabilities = registry.capabilities(&model)?;
        Some(TurnModel {
            endpoint,
            model,
            api,
            capabilities,
        })
    }
}

/// 从产品的 agent 配置构建模型注册表（装配链唯一入口：
/// daemon 启动装配与 core 热重载都走它）。
pub fn build_router(cfg: &AgentSettings, prompt: &dyn PromptText) -> Result<Catalog, String> {
    let endpoints = build_endpoints(cfg, prompt)?;
    let ids: Vec<String> = endpoints.iter().map(|(_, info)| info.id.clone()).collect();
    let selection = if cfg.model.trim().is_empty() {
        None
    } else {
        Some(parse_model_selection(&cfg.routes, &ids, cfg.model.trim())?)
    };
    Ok(Catalog::from_endpoints(endpoints)?
        .with_routes(cfg.routes.clone())
        .with_default_selection(selection))
}

/// 端点条目：EndpointConfig 模板 + 它的端点描述
type EndpointRoute = (EndpointConfig, EndpointInfo);

fn build_endpoints(
    cfg: &AgentSettings,
    prompt: &dyn PromptText,
) -> Result<Vec<EndpointRoute>, String> {
    let infos = resolve_infos(cfg)?;

    let mut providers = Vec::new();
    for info in infos {
        let headers = merge_headers(cfg, &info);
        if let Some((name, _)) = headers
            .iter()
            .find(|(name, value)| !wem_agent_core::model_api::http::is_valid_header(name, value))
        {
            return Err(format!(
                "provider '{}' 的 HTTP header '{name}' 名字或值非法",
                info.id
            ));
        }
        let endpoint_model = info
            .models
            .first()
            .map(|m| m.id().to_string())
            .unwrap_or_default();
        // 两级配置合流成端点构造参数（局域优先，全局兜底）
        let mut provider_cfg = EndpointConfig {
            wire: info.protocol,
            api_key: info.api_key().unwrap_or_default(),
            base_url: info.base_url.clone(),
            model: endpoint_model,
            max_tokens: info.max_tokens.unwrap_or(cfg.max_tokens),
            http_headers: headers,
            temperature: None,
            reasoning_effort: None,
            thinking_enabled: None,
            thinking_budget: None,
            // vision 声明随模型条目（未声明 = 纯文本模型，图片投影降级为文字）
            vision_models: info.vision_models(),
            allow_empty_signature: info.allow_empty_signature,
            // 图片降级文案是模型可见的话，由业务从 PromptText 取（内核不定）
            no_vision_text: Some(prompt.no_vision_support()),
            // 缓存路由 key 是会话一级的值，装配端点模板时不填，Turn 开始按 agent 填
            prompt_cache_key: None,
        };
        apply_generation_defaults(&mut provider_cfg, cfg, &info);

        providers.push((provider_cfg, info));
    }
    Ok(providers)
}

/// providers 未配置 = 配置缺失（无内置表，端点定义全在用户配置）
fn resolve_infos(cfg: &AgentSettings) -> Result<Vec<EndpointInfo>, String> {
    if cfg.endpoints.is_empty() {
        return Err(
            "wem.json 未配置 [agent].endpoints（无内置端点表，需在配置文件定义端点）".into(),
        );
    }
    Ok(cfg.endpoints.clone())
}

/// headers 合流：局域 http_headers 先占位，全局 custom_headers 只补缺（同名不覆盖）
fn merge_headers(
    cfg: &AgentSettings,
    info: &EndpointInfo,
) -> std::collections::HashMap<String, String> {
    let mut headers = info.headers_hashmap();
    for (k, v) in &cfg.custom_headers {
        headers.entry(k.clone()).or_insert_with(|| v.clone());
    }
    headers
}

/// 生成参数合流：思考类参数局域优先、全局兜底
fn apply_generation_defaults(
    provider: &mut EndpointConfig,
    cfg: &AgentSettings,
    info: &EndpointInfo,
) {
    provider.reasoning_effort = info
        .reasoning_effort
        .clone()
        .or_else(|| cfg.reasoning_effort.clone());
    provider.thinking_enabled = info.thinking_enabled.or(cfg.thinking_enabled);
    provider.thinking_budget = info.thinking_budget.or(cfg.thinking_budget);
    provider.temperature = info.temperature;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::endpoints::declaration::test_model;
    use wem_agent_core::model_api::ModelApiKind;

    fn settings() -> AgentSettings {
        AgentSettings::default()
    }

    fn deepseek_like() -> EndpointInfo {
        EndpointInfo {
            id: "deepseek".into(),
            name: "DeepSeek".into(),
            base_url: "https://api.deepseek.com".into(),
            protocol: ModelApiKind::Responses,
            api_key: None,
            env_key: Some("DEEPSEEK_API_KEY".into()),
            reasoning_effort: None,
            thinking_enabled: None,
            thinking_budget: None,
            max_tokens: None,
            temperature: None,
            http_headers: Default::default(),
            env_http_headers: Default::default(),
            models: vec![test_model("deepseek-v4-flash", None)],
            allow_empty_signature: false,
        }
    }

    #[test]
    fn empty_providers_is_config_error() {
        // 无内置表：providers 空 → 报错（端点定义必须在 wem.json）
        assert!(
            build_router(
                &settings(),
                &crate::agent::sessions::prompt_text::DefaultPrompt
            )
            .is_err()
        );
        let mut cfg = settings();
        cfg.endpoints = vec![deepseek_like()];
        assert!(build_router(&cfg, &crate::agent::sessions::prompt_text::DefaultPrompt).is_ok());
    }

    #[test]
    fn local_headers_win_over_global() {
        // 同名 header：局域优先，全局只补缺（两级配置原则）
        let mut cfg = settings();
        cfg.custom_headers.insert("X-Sign".into(), "global".into());
        cfg.custom_headers.insert("X-Extra".into(), "yes".into());
        let mut info = deepseek_like();
        info.http_headers.insert("X-Sign".into(), "local".into());

        let headers = merge_headers(&cfg, &info);
        assert_eq!(headers.get("X-Sign").map(String::as_str), Some("local"));
        assert_eq!(headers.get("X-Extra").map(String::as_str), Some("yes"));
    }

    #[test]
    fn provider_config_local_overrides_global() {
        let mut cfg = settings();
        cfg.reasoning_effort = Some("high".into());
        cfg.thinking_budget = Some(2048);
        let mut info = deepseek_like();
        info.reasoning_effort = Some("max".into());

        let mut provider = EndpointConfig::default();
        apply_generation_defaults(&mut provider, &cfg, &info);
        // 局域有值 → 局域赢
        assert_eq!(provider.reasoning_effort.as_deref(), Some("max"));
        // 局域 None → 全局兜底
        assert_eq!(provider.thinking_budget, Some(2048));
    }

    /// 换「走哪家供应商」只换下一轮交回的那个对象：配置（热重载整份快照换掉）改完，
    /// 同一个 agent 的下一轮 resolve 拿到的是另一个 provider——内核一行不动
    #[test]
    fn switching_the_provider_choice_hands_the_next_turn_another_object() {
        use crate::agent::config::AgentConfig;
        use crate::agent::hook::HookEngine;
        use crate::agent::sessions::runtime_config::{RuntimeConfig, snapshot};

        let registry = |provider: Option<&str>| {
            let mut cfg = settings();
            cfg.model = provider.map(str::to_string).unwrap_or_default();
            // 具名路由 auto：包住这两家（顺序 = 试的顺序）
            cfg.routes.insert(
                "auto".to_string(),
                crate::agent::settings::RouteConfig {
                    endpoints: vec!["openai".to_string(), "gateway".to_string()],
                },
            );
            cfg.endpoints = vec![
                EndpointInfo {
                    id: "openai".into(),
                    models: vec![test_model("gpt-x", None)],
                    ..deepseek_like()
                },
                EndpointInfo {
                    id: "gateway".into(),
                    base_url: "https://gateway.invalid".into(),
                    models: vec![test_model("gw-model", None)],
                    ..deepseek_like()
                },
            ];
            build_router(&cfg, &crate::agent::sessions::prompt_text::DefaultPrompt)
                .expect("装配测试用的模型登记表")
        };
        let runtime_config = |provider: Option<&str>| -> RuntimeConfig {
            RuntimeConfig {
                catalog: registry(provider),
                hooks: HookEngine::new(vec![]),
                max_sub_agents: 10,
                idle_timeout_secs: 300,
                context_limits: Default::default(),
                harness: Default::default(),
                compaction_selection: None,
            }
        };
        let configs = AgentConfigTable::empty();
        configs.write().unwrap_or_else(|e| e.into_inner()).insert(
            "main-s1".to_string(),
            AgentConfig {
                // 空模型 = 用这一版的默认选择（热重载换的正是它）；点名了模型才会盖过它
                model: String::new(),
                ..Default::default()
            },
        );
        let snap = snapshot(runtime_config(Some("auto/gpt-x")));
        let router = RegisteredRouter::new(snap.clone(), configs, "main-s1".to_string());
        let endpoint_of = |router: &RegisteredRouter| {
            router
                .resolve("")
                .unwrap_or_else(|failure| panic!("路由应成功：{}", failure.message))
                .endpoint
        };

        assert_eq!(
            router
                .resolve("")
                .unwrap_or_else(|failure| panic!("路由应成功：{}", failure.message))
                .endpoint,
            "auto",
            "路由选择交回的是路由名，真正服务的那一家由流带"
        );
        // 热重载 = 整份快照换掉：下一轮换成指定的那一家
        *snap.write().unwrap_or_else(|e| e.into_inner()) =
            Arc::new(runtime_config(Some("openai/gpt-x")));
        assert_eq!(endpoint_of(&router), "openai");
        // 点名端点 + 它声明的模型：固定那一家
        *snap.write().unwrap_or_else(|e| e.into_inner()) =
            Arc::new(runtime_config(Some("gateway/gw-model")));
        assert_eq!(endpoint_of(&router), "gateway");
        // 点名的端点没声明选中的模型：当场点名，不静默换别家
        *snap.write().unwrap_or_else(|e| e.into_inner()) =
            Arc::new(runtime_config(Some("gateway/gpt-x")));
        let failure = router
            .resolve("")
            .err()
            .expect("点名的端点没声明选中的模型应报错");
        assert!(failure.message.contains("gateway"), "{}", failure.message);
        assert!(failure.message.contains("gpt-x"), "{}", failure.message);
        // 不点名端点时由模型名找到声明它的端点
        *snap.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(runtime_config(None));
        assert_eq!(
            endpoint_of(&router),
            "openai",
            "不写 provider 时由模型名找到声明它的端点"
        );
    }
}
