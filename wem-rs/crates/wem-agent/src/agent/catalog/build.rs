//! 模型设置（[agent] 段的端点、路由、生成参数）→ 模型目录。
//!
//! 把全局默认与每个端点的局域配置合流成 EndpointConfig，交给 ModelApi 构造
//! 入口，再组装成目录与路由表。配置文件的读取与热重载在 daemon；
//! 这里只收合流前的 ModelSettings，不认识产品设置。

use std::collections::HashMap;

use crate::agent::catalog::catalog::Catalog;
use crate::agent::catalog::declaration::EndpointInfo;
use crate::agent::catalog::model_settings::ModelSettings;
use crate::agent::catalog::selection::parse_model_selection;

use crate::agent::config::AgentConfig;
use wem_agent_core::agent::runtime::ResolveFailure;
use wem_agent_core::model::EndpointConfig;
use wem_agent_core::model::Model;

/// 按一份 agent 配置在目录里解析这一轮的模型。配置表与快照从哪来是调用方的事，
/// 路由规则只有这一份：产品的 ConfigSelector（查会话配置表）与独立使用的
/// ByNameSelector 都走它。key 是缓存路由键：同一会话（同一 agent）的前缀才可能命中
pub(crate) fn resolve_configured(
    config: &AgentConfig,
    registry: &Catalog,
    key: &str,
) -> Result<Model, ResolveFailure> {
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
    match registry.resolve_turn(
        lookup,
        config.temperature,
        config.thinking.as_deref(),
        Some(key),
    ) {
        Ok((_endpoint, model, api)) => {
            let Some(capabilities) = registry.capabilities(&model) else {
                return Err(ResolveFailure {
                    message: format!("模型 '{model}' 的能力查不到（登记表不一致）"),
                    requested,
                    capabilities: None,
                });
            };
            Ok(Model {
                name: model,
                api,
                capabilities,
            })
        }
        Err(message) => Err(ResolveFailure {
            capabilities: registry.capabilities(&requested),
            requested,
            message,
        }),
    }
}

/// 从模型设置构建目录（装配链唯一入口：daemon 启动装配与热重载都走它）。
pub fn build_catalog(settings: &ModelSettings) -> Result<Catalog, String> {
    let endpoints = build_endpoints(settings)?;
    let ids: Vec<String> = endpoints.iter().map(|(_, info)| info.id.clone()).collect();
    let selection = if settings.model.trim().is_empty() {
        None
    } else {
        Some(parse_model_selection(
            &settings.routes,
            &ids,
            settings.model.trim(),
        )?)
    };
    Ok(Catalog::from_endpoints(endpoints)?
        .with_routes(settings.routes.clone())
        .with_default_selection(selection))
}

/// 端点条目：EndpointConfig 模板 + 它的端点描述
type EndpointRoute = (EndpointConfig, EndpointInfo);

fn build_endpoints(settings: &ModelSettings) -> Result<Vec<EndpointRoute>, String> {
    let infos = resolve_infos(settings)?;

    let mut providers = Vec::new();
    for info in infos {
        let headers = merge_headers(settings, &info);
        if let Some((name, _)) = headers
            .iter()
            .find(|(name, value)| !wem_agent_core::model::http::is_valid_header(name, value))
        {
            return Err(format!(
                "端点 '{}' 的 HTTP header '{name}' 名字或值非法",
                info.id
            ));
        }
        let endpoint_model = info
            .models
            .first()
            .map(|m| m.id().to_string())
            .unwrap_or_default();
        // 两级配置合流成端点构造参数（局域优先，全局兜底）
        let mut endpoint = EndpointConfig {
            api_key: info.api_key().unwrap_or_default(),
            base_url: info.base_url.clone(),
            model: endpoint_model,
            max_tokens: info.max_tokens.unwrap_or(settings.max_tokens),
            http_headers: headers,
            temperature: None,
            default_temperature: None,
            reasoning_effort: None,
            thinking_enabled: None,
            thinking_budget: None,
            // vision 声明随模型条目（未声明 = 纯文本模型，图片投影降级为文字）
            vision_models: info.vision_models(),
            allow_empty_signature: info.allow_empty_signature,
            // 图片降级文案是模型可见的话，由调用方从文案组件取了放进设置（内核不定）
            no_vision_text: settings.no_vision_text.clone(),
            // 缓存路由 key 是会话一级的值，装配端点模板时不填，Turn 开始按 agent 填
            prompt_cache_key: None,
        };
        apply_generation_defaults(&mut endpoint, settings, &info);

        providers.push((endpoint, info));
    }
    Ok(providers)
}

/// 端点未配置 = 配置缺失（无内置表，端点定义全在用户配置）
fn resolve_infos(settings: &ModelSettings) -> Result<Vec<EndpointInfo>, String> {
    if settings.endpoints.is_empty() {
        return Err(
            "wem.json 未配置 [agent].endpoints（无内置端点表，需在配置文件定义端点）".into(),
        );
    }
    Ok(settings.endpoints.clone())
}

/// headers 合流：局域 http_headers 先占位，全局 custom_headers 只补缺（同名不覆盖）
fn merge_headers(settings: &ModelSettings, info: &EndpointInfo) -> HashMap<String, String> {
    let mut headers = info.headers_hashmap();
    for (k, v) in &settings.custom_headers {
        headers.entry(k.clone()).or_insert_with(|| v.clone());
    }
    headers
}

/// 生成参数合流：思考类参数局域优先、全局兜底
fn apply_generation_defaults(
    endpoint: &mut EndpointConfig,
    settings: &ModelSettings,
    info: &EndpointInfo,
) {
    endpoint.reasoning_effort = info
        .reasoning_effort
        .clone()
        .or_else(|| settings.reasoning_effort.clone());
    endpoint.thinking_enabled = info.thinking_enabled.or(settings.thinking_enabled);
    endpoint.thinking_budget = info.thinking_budget.or(settings.thinking_budget);
    endpoint.temperature = info.temperature;
    endpoint.default_temperature = Some(settings.temperature);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::catalog::declaration::test_model;
    use wem_agent_core::model::ModelApiKind;

    fn settings() -> ModelSettings {
        ModelSettings::default()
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
    fn empty_endpoints_is_config_error() {
        // 无内置表：端点空 → 报错（端点定义必须在 wem.json）
        assert!(build_catalog(&settings()).is_err());
        let mut cfg = settings();
        cfg.endpoints = vec![deepseek_like()];
        assert!(build_catalog(&cfg).is_ok());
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

    /// 会话占位不改装配校验：${session_id} 是合法的 header 值，装配原样带下去，
    /// 换成会话标识是发请求那一刻的事
    #[test]
    fn session_placeholder_survives_assembly_unchanged() {
        let mut cfg = settings();
        let mut info = deepseek_like();
        info.http_headers
            .insert("x-opencode-session".into(), "${session_id}".into());
        cfg.endpoints = vec![info];

        let routes = build_endpoints(&cfg).expect("带占位的 header 值合法，装配不该拒");
        let (endpoint, _) = routes.into_iter().next().expect("配置里只有一个端点");
        assert_eq!(
            endpoint.http_headers,
            HashMap::from([(
                "x-opencode-session".to_string(),
                "${session_id}".to_string()
            )])
        );
    }

    #[test]
    fn endpoint_settings_local_overrides_global() {
        let mut cfg = settings();
        cfg.reasoning_effort = Some("high".into());
        cfg.thinking_budget = Some(2048);
        let mut info = deepseek_like();
        info.reasoning_effort = Some("max".into());

        let mut endpoint = EndpointConfig::default();
        apply_generation_defaults(&mut endpoint, &cfg, &info);
        // 局域有值 → 局域赢
        assert_eq!(endpoint.reasoning_effort.as_deref(), Some("max"));
        // 局域 None → 全局兜底
        assert_eq!(endpoint.thinking_budget, Some(2048));
    }
}
