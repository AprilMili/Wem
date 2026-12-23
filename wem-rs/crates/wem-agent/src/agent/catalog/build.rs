//! 模型设置（[agent] 段的端点、路由、生成参数）→ 模型目录。
//!
//! 把全局默认与每个端点的局域配置合流成 EndpointConfig，交给 ModelApi 构造
//! 入口，再组装成目录与路由表。配置文件的读取与热重载在 daemon；
//! 这里只收合流前的 ModelSettings，不认识产品设置。

use std::collections::{BTreeMap, HashMap};

use crate::agent::catalog::declaration::EndpointInfo;
use crate::agent::catalog::errors::route_without_endpoints;
use crate::agent::catalog::model_catalog::Catalog;
use crate::agent::catalog::model_settings::{ModelSettings, RouteConfig};

use crate::agent::config::SessionAgentSettings;
use wem_agent_core::agent::runtime::ResolveFailure;
use wem_agent_core::model::Model;
use wem_provider::EndpointConfig;

/// 按一份会话级设置在目录里解析这一轮的模型。设置表与快照从哪来是调用方的事，
/// 路由规则只有这一份：产品的 ConfigSelector（查会话配置表）与独立使用的
/// ByNameSelector 都走它。key 是缓存路由键：同一会话（同一 agent）的前缀才可能命中
pub(crate) fn resolve_configured(
    settings: &SessionAgentSettings,
    registry: &Catalog,
    key: &str,
) -> Result<Model, ResolveFailure> {
    // 交给 route 的仍是「有没有点名」的原始事实：空 = 走这一版的默认选择（[agent].model）
    let lookup = if settings.model.trim().is_empty() {
        ""
    } else {
        settings.model.trim()
    };
    match registry.resolve_turn(lookup, settings.temperature, settings.thinking, Some(key)) {
        Ok(resolved) => Ok(Model {
            name: resolved.model,
            api: resolved.api,
            capabilities: resolved.capabilities,
        }),
        // 失败也把「请求的是哪个模型、它声明了什么窗口」交下去：预算按声明窗口算，
        // 查不到（没注册、裸模型名有歧义）才退全局额度
        Err(message) => Err(ResolveFailure {
            requested: registry.requested_name(lookup).to_string(),
            capabilities: registry.capabilities(registry.requested_name(lookup)),
            message,
        }),
    }
}

/// 从模型设置构建目录（装配链唯一入口：daemon 启动装配与热重载都走它）。
pub fn build_catalog(settings: &ModelSettings) -> Result<Catalog, String> {
    let endpoints = build_endpoints(settings)?;
    let catalog = Catalog::from_endpoints(endpoints)?;
    validate_routes(&settings.routes, &catalog.provider_ids())?;
    let catalog = catalog
        .with_routes(settings.routes.clone())
        .with_thinking_default(settings.thinking);
    // [agent].model 在这里就解析成具体选择：写法错、模型没声明、裸模型名多命中都在
    // 注册时点名（不等第一轮），解析出来的选择一定指到确定的端点或路由
    let selection = if settings.model.trim().is_empty() {
        None
    } else {
        Some(
            catalog
                .parse_selection(settings.model.trim())
                .map_err(|error| {
                    format!(
                        "[agent].model = \"{}\" 无效：{error}",
                        settings.model.trim()
                    )
                })?,
        )
    };
    Ok(catalog.with_default_selection(selection))
}

/// 路由表自身要立得住：名字能写进选择串（非空、不含 "/"、不跟端点 id 同名），候选端点
/// 都在配置里、且至少列一个。留到取接口那一轮才炸，用户只会看到「不认识的路由」——
/// 写的明明就是它
fn validate_routes(
    routes: &BTreeMap<String, RouteConfig>,
    endpoint_ids: &[String],
) -> Result<(), String> {
    for (name, route) in routes {
        if name.trim().is_empty() {
            return Err("路由名不能为空：[routes] 的键就是选择串 \"/\" 左边那一半".to_string());
        }
        if name.contains('/') {
            return Err(format!(
                "路由名 '{name}' 含 \"/\"：选择串按第一个 \"/\" 切开，路由名里不能有 \"/\""
            ));
        }
        if endpoint_ids.iter().any(|id| id == name) {
            return Err(format!(
                "路由名 '{name}' 与端点 id 同名：选择串 \"{name}/<模型>\" 只会认路由，那个端点就选不到了；改掉其中一个名字"
            ));
        }
        if route.endpoints.is_empty() {
            return Err(route_without_endpoints(name));
        }
        if let Some(missing) = route
            .endpoints
            .iter()
            .find(|id| !endpoint_ids.iter().any(|existing| existing == *id))
        {
            return Err(format!(
                "路由 '{name}' 列的端点 '{missing}' 不存在；配置里的端点是：{}",
                endpoint_ids.join("、")
            ));
        }
    }
    Ok(())
}

/// 端点条目：EndpointConfig 模板 + 它的端点描述
type EndpointRoute = (EndpointConfig, EndpointInfo);

fn build_endpoints(settings: &ModelSettings) -> Result<Vec<EndpointRoute>, String> {
    let infos = resolve_infos(settings)?;

    let mut providers = Vec::new();
    for info in infos {
        // 漏了 scheme 的地址（api.deepseek.com）到发请求那一刻才报「连接失败」，看不出是
        // 配置写错
        let base_url = info.base_url.trim();
        if base_url != info.base_url {
            return Err(format!(
                "端点 '{}' 的 base_url '{}' 带首尾空白：写成 \"{base_url}\"",
                info.id, info.base_url
            ));
        }
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err(format!(
                "端点 '{}' 的 base_url '{}' 要以 http:// 或 https:// 开头",
                info.id, info.base_url
            ));
        }
        let headers = merge_headers(settings, &info);
        if let Some((name, _)) = headers
            .iter()
            .find(|(name, value)| !wem_provider::http::is_valid_header(name, value))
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
            // 思考档位每轮由 for_turn 写入（合流在取接口那一刻），模板上不留值
            thinking: wem_agent_core::model::ThinkingLevel::Off,
            thinking_budget: info.thinking_budget.or(settings.thinking_budget),
            // vision 声明随模型条目（未声明 = 纯文本模型，图片投影降级为文字）
            vision_models: info.vision_models(),
            allow_empty_signature: info.allow_empty_signature,
            // 图片降级文案是模型可见的话，由调用方从文案组件取了放进设置（内核不定）
            no_vision_text: settings.no_vision_text.clone(),
            // 缓存路由 key 是会话一级的值，装配端点模板时不填，Turn 开始按 agent 填
            prompt_cache_key: None,
            // 工具更新档位随模型能力走，模板上不留值
            tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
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

/// 温度合流：端点写死的优先，全局的作兜底
fn apply_generation_defaults(
    endpoint: &mut EndpointConfig,
    settings: &ModelSettings,
    info: &EndpointInfo,
) {
    endpoint.temperature = info.temperature;
    endpoint.default_temperature = Some(settings.temperature);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::catalog::declaration::test_model;
    use crate::agent::config::{EffectiveThinking, SessionAgentSettings, ThinkingLayer};
    use wem_agent_core::model::ThinkingLevel::{Low, Off};
    use wem_provider::ModelApiKind;

    fn settings() -> ModelSettings {
        ModelSettings::default()
    }

    fn catalog_error(result: Result<Catalog, String>) -> String {
        match result {
            Ok(_) => panic!("expected catalog error"),
            Err(error) => error,
        }
    }

    fn deepseek_like() -> EndpointInfo {
        EndpointInfo {
            id: "deepseek".into(),
            name: "DeepSeek".into(),
            base_url: "https://api.deepseek.com".into(),
            protocol: ModelApiKind::Responses,
            api_key: None,
            env_key: Some("DEEPSEEK_API_KEY".into()),
            thinking: None,
            thinking_budget: None,
            max_tokens: None,
            temperature: None,
            http_headers: Default::default(),
            env_http_headers: Default::default(),
            models: vec![test_model("deepseek-v4-flash", None)],
            allow_empty_signature: false,
        }
    }

    /// 与 deepseek_like 声明同一批模型的第二家端点（路由 failover 的另一头）
    fn gateway_like() -> EndpointInfo {
        EndpointInfo {
            id: "gateway".into(),
            name: "Gateway".into(),
            base_url: "https://gateway.invalid".into(),
            ..deepseek_like()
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

    /// 思考预算：端点写了用端点的，没写用全局的；温度同理（端点写死的优先，全局兜底）
    #[test]
    fn endpoint_budget_and_temperature_take_local_over_global() {
        let mut cfg = settings();
        cfg.thinking_budget = Some(2048);
        cfg.endpoints = vec![deepseek_like()];
        let budget_of = |cfg: &ModelSettings| {
            build_endpoints(cfg)
                .expect("端点声明合法")
                .into_iter()
                .next()
                .expect("配置里只有一个端点")
                .0
                .thinking_budget
        };
        assert_eq!(budget_of(&cfg), Some(2048), "端点没写：用全局的");

        let mut local = deepseek_like();
        local.thinking_budget = Some(1024);
        cfg.endpoints = vec![local];
        assert_eq!(budget_of(&cfg), Some(1024), "端点写了：端点的赢");

        let mut endpoint = EndpointConfig::default();
        apply_generation_defaults(&mut endpoint, &cfg, &deepseek_like());
        assert_eq!(endpoint.default_temperature, Some(cfg.temperature));
        assert_eq!(
            endpoint.thinking, Off,
            "模板上不留档位：每轮由 for_turn 写入"
        );
    }

    /// [agent].thinking 跟着目录走：没设会话档就按它生效。模型不声明支持时夹成 off
    /// （is_clamped，层仍是全局）
    #[test]
    fn the_global_thinking_default_is_carried_by_the_catalog() {
        let mut cfg = settings();
        cfg.endpoints = vec![deepseek_like()];
        cfg.thinking = Low;
        let catalog = build_catalog(&cfg).expect("目录");
        let config = SessionAgentSettings::default();
        let shown = catalog.resolve_window(&config);
        assert_eq!(shown.model, "deepseek-v4-flash");
        assert_eq!(
            shown.thinking,
            EffectiveThinking {
                requested: Low,
                level: Off,
                layer: ThinkingLayer::Global
            },
            "测试夹具的模型不声明思考档"
        );
        assert!(shown.thinking.is_clamped());
    }

    /// 端点要写一个 http(s) 地址：漏了 scheme 的地址到发请求那一刻才报「连接失败」
    #[test]
    fn endpoint_base_url_must_be_http() {
        let mut cfg = settings();
        let mut info = deepseek_like();
        info.base_url = "api.deepseek.com".into();
        cfg.endpoints = vec![info];
        let error = catalog_error(build_catalog(&cfg));
        assert!(
            error.contains("deepseek") && error.contains("base_url"),
            "{error}"
        );
        assert!(error.contains("http"), "{error}");
    }

    /// 路由表自身的错在注册时按名字点名：同名、候选端点不存在、没列端点
    #[test]
    fn invalid_routes_are_rejected_by_name() {
        let mut cfg = settings();
        cfg.endpoints = vec![deepseek_like()];
        cfg.routes.insert(
            "deepseek".into(),
            RouteConfig {
                endpoints: vec!["deepseek".into()],
            },
        );
        let error = catalog_error(build_catalog(&cfg));
        assert!(
            error.contains("同名") && error.contains("deepseek"),
            "{error}"
        );

        let mut cfg = settings();
        cfg.endpoints = vec![deepseek_like()];
        cfg.routes.insert(
            "auto".into(),
            RouteConfig {
                endpoints: vec!["nope".into()],
            },
        );
        let error = catalog_error(build_catalog(&cfg));
        assert!(error.contains("auto") && error.contains("nope"), "{error}");
        assert!(error.contains("deepseek"), "要点名列可用的端点：{error}");

        let mut cfg = settings();
        cfg.endpoints = vec![deepseek_like()];
        cfg.routes.insert("auto".into(), RouteConfig::default());
        let error = catalog_error(build_catalog(&cfg));
        assert!(error.contains("auto"), "{error}");
    }

    /// [agent].model 点名的模型要真有端点声明：模型名写错在注册时点名，不等到第一轮
    #[test]
    fn a_default_selection_naming_an_unknown_model_is_rejected_by_name() {
        let mut cfg = settings();
        cfg.endpoints = vec![deepseek_like()];
        cfg.model = "deepseek/deepseek-v5".into();
        let error = catalog_error(build_catalog(&cfg));
        assert!(error.contains("[agent].model"), "{error}");
        assert!(error.contains("端点 'deepseek'"), "{error}");
        assert!(error.contains("deepseek-v5"), "{error}");
        assert!(
            error.contains("deepseek-v4-flash"),
            "要点名这个端点声明了什么：{error}"
        );

        // 点名的端点与模型都对得上时才通过
        cfg.model = "deepseek/deepseek-v4-flash".into();
        assert!(build_catalog(&cfg).is_ok());
    }

    /// [agent].model 写裸模型名：全目录唯一命中就落到声明它的那个端点
    #[test]
    fn a_unique_bare_model_name_in_agent_model_is_accepted() {
        use crate::agent::catalog::{ModelSelection, ModelSelectionPath};

        let mut cfg = settings();
        cfg.endpoints = vec![deepseek_like()];
        cfg.model = "deepseek-v4-flash".into();
        let catalog = build_catalog(&cfg).expect("裸模型名唯一命中应通过");
        assert_eq!(
            catalog.default_selection(),
            Some(&ModelSelection {
                path: ModelSelectionPath::Endpoint("deepseek".into()),
                model: "deepseek-v4-flash".into(),
            })
        );
    }

    /// 同名模型声明在两个端点上、路由列两家：这正是 failover 的配置，注册通过；
    /// 裸模型名有歧义，注册期就点名两家让人写全名（不等第一轮）
    #[test]
    fn a_route_over_two_endpoints_declaring_the_same_model_is_legal() {
        use crate::agent::catalog::{ModelSelection, ModelSelectionPath};

        let mut cfg = settings();
        cfg.endpoints = vec![deepseek_like(), gateway_like()];
        cfg.routes.insert(
            "auto".into(),
            RouteConfig {
                endpoints: vec!["deepseek".into(), "gateway".into()],
            },
        );

        cfg.model = "auto/deepseek-v4-flash".into();
        let catalog = build_catalog(&cfg).expect("同名模型两端点 + 路由应合法");
        assert_eq!(
            catalog.default_selection(),
            Some(&ModelSelection {
                path: ModelSelectionPath::Route("auto".into()),
                model: "deepseek-v4-flash".into(),
            })
        );
        assert_eq!(
            catalog.list_models(),
            vec!["deepseek/deepseek-v4-flash", "gateway/deepseek-v4-flash"],
            "同名模型在清单里各占一条（带端点前缀）"
        );

        cfg.model = "deepseek-v4-flash".into();
        let error = catalog_error(build_catalog(&cfg));
        assert!(error.contains("[agent].model"), "{error}");
        assert!(error.contains("deepseek"), "{error}");
        assert!(error.contains("gateway"), "{error}");
        assert!(error.contains("请写"), "要点明怎么写全名：{error}");
    }
}
