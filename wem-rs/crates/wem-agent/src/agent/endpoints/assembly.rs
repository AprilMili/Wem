//! 端点装配 —— 产品配置（[agent] 段 + providers 列表）→ 模型注册表
//!
//! 这是产品侧的编排，不属于 provider 模块：把全局默认与每个服务商的局域
//! 配置合流成 ProviderConfig，交给 Provider 构造入口，
//! 再组装成路由表。配置文件的读取与热重载在 daemon 层；
//! provider 模块本身只收合流后的参数，不认识 AgentSettings。

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crate::agent::endpoints::declaration::ProviderInfo;
use crate::agent::endpoints::registry::ModelRegistry;
use crate::agent::settings::AgentSettings;

use wem_agent_core::agent::prompt_text::PromptText;
use wem_agent_core::agent::runtime::{ModelRouter, RouteFailure, TurnModel};
use wem_agent_core::provider::ProviderConfig;

/// 内核的问路口：拿端点注册表回答「这一轮用哪个模型」。
/// 注册表热重载是原地换内容（同一把锁），所以这里持一份 Arc 就够，
/// 换档后下一次问就是新表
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
/// 更新处改写；路由与界面投影都读它
pub type AgentConfigTable = Arc<RwLock<HashMap<String, crate::agent::config::AgentConfig>>>;

/// 空表（装配点建会话时调用一次，之后与 Session 共享同一份）
pub fn new_configs() -> AgentConfigTable {
    Arc::new(RwLock::new(HashMap::new()))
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
        let registry = &current.models;
        // 空串落默认模型的判据在注册表；失败路径带着 requested 与窗口回去
        let (requested, requested_window) = registry.resolve_window(&config.model);
        let requested = requested.to_string();
        match registry.resolve_route(&requested, config.temperature, config.thinking.as_deref()) {
            Ok((model, provider)) => {
                let window = registry.context_budget(&model);
                Ok(TurnModel {
                    model,
                    provider,
                    window,
                })
            }
            Err(message) => Err(RouteFailure {
                requested,
                window: requested_window,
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
        let registry = &current.models;
        let (model, provider) = registry
            .resolve_route(&fb_model, config.temperature, config.thinking.as_deref())
            .ok()?;
        let window = registry.context_budget(&model);
        Some(TurnModel {
            model,
            provider,
            window,
        })
    }
}

/// 从产品的 agent 配置构建模型注册表（装配链唯一入口：
/// daemon 启动装配与 core 热重载都走它）。
pub fn build_registry(
    cfg: &AgentSettings,
    prompt: &dyn PromptText,
) -> Result<ModelRegistry, String> {
    let providers = build_endpoints(cfg, prompt)?;
    ModelRegistry::from_providers(providers, cfg.default_model.clone())
}

/// 端点条目：ProviderConfig 模板 + 它的端点描述
type EndpointRoute = (ProviderConfig, ProviderInfo);

/// 逐个服务商合流出 Turn 配置模板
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
            .find(|(name, value)| !wem_agent_core::provider::http::is_valid_header(name, value))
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
            .unwrap_or_else(|| cfg.default_model.clone());
        // 两级配置合流成端点构造参数（局域优先，全局兜底）
        let mut provider_cfg = ProviderConfig {
            wire: info.wire,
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
        };
        apply_generation_defaults(&mut provider_cfg, cfg, &info);

        providers.push((provider_cfg, info));
    }
    Ok(providers)
}

/// providers 未配置 = 配置缺失（无内置表，端点定义全在用户配置）
fn resolve_infos(cfg: &AgentSettings) -> Result<Vec<ProviderInfo>, String> {
    if cfg.providers.is_empty() {
        return Err(
            "wem.json 未配置 [agent].providers（无内置端点表，需在配置文件定义 provider）".into(),
        );
    }
    Ok(cfg.providers.clone())
}

/// headers 合流：局域 http_headers 先占位，全局 custom_headers 只补缺（同名不覆盖）
fn merge_headers(
    cfg: &AgentSettings,
    info: &ProviderInfo,
) -> std::collections::HashMap<String, String> {
    let mut headers = info.headers_hashmap();
    for (k, v) in &cfg.custom_headers {
        headers.entry(k.clone()).or_insert_with(|| v.clone());
    }
    headers
}

/// 生成参数合流：思考类参数局域优先、全局兜底
fn apply_generation_defaults(
    provider: &mut ProviderConfig,
    cfg: &AgentSettings,
    info: &ProviderInfo,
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
    use crate::agent::endpoints::declaration::ModelInfo;
    use wem_agent_core::provider::WireApi;

    fn settings() -> AgentSettings {
        AgentSettings::default()
    }

    fn deepseek_like() -> ProviderInfo {
        ProviderInfo {
            id: "deepseek".into(),
            name: "DeepSeek".into(),
            base_url: "https://api.deepseek.com".into(),
            wire: WireApi::Responses,
            api_key: None,
            env_key: Some("DEEPSEEK_API_KEY".into()),
            reasoning_effort: None,
            thinking_enabled: None,
            thinking_budget: None,
            max_tokens: None,
            temperature: None,
            http_headers: Default::default(),
            env_http_headers: Default::default(),
            models: vec![ModelInfo::Id("deepseek-v4-flash".into())],
            allow_empty_signature: false,
        }
    }

    #[test]
    fn empty_providers_is_config_error() {
        // 无内置表：providers 空 → 报错（端点定义必须在 wem.json）
        assert!(
            build_registry(
                &settings(),
                &crate::agent::sessions::prompt_text::DefaultPrompt
            )
            .is_err()
        );
        let mut cfg = settings();
        cfg.providers = vec![deepseek_like()];
        assert!(build_registry(&cfg, &crate::agent::sessions::prompt_text::DefaultPrompt).is_ok());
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

        let mut provider = ProviderConfig::default();
        apply_generation_defaults(&mut provider, &cfg, &info);
        // 局域有值 → 局域赢
        assert_eq!(provider.reasoning_effort.as_deref(), Some("max"));
        // 局域 None → 全局兜底
        assert_eq!(provider.thinking_budget, Some(2048));
    }
}
