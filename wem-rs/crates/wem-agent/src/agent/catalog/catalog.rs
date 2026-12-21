//! 模型声明与路由表。
//!
//! 从各 EndpointInfo 建出「模型名到端点配置」的路由：模型名 → 走哪条 wire
//! （EndpointConfig 模板）+ 声明的上下文预算。每个 Turn 开始时取一份配置模板，
//! 写入本次模型和会话级生成参数，再交给造法得到这一轮用的 Provider。
//! 造实例是 factory 的事：登记表只交出配置模板，不认识具体的协议。

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use wem_agent_core::model::ModelCapabilities;
use wem_agent_core::model::{EndpointConfig, ModelApi, ModelApiFactory};
use wem_agent_core::model::{ModelApiKind, build_model_api, normalize_model};

/// 默认的造法：按报文种类现造。它只是把 `build_model_api` 包成一个 `ModelApiFactory`
fn default_factory() -> Arc<dyn ModelApiFactory> {
    Arc::new(|kind: ModelApiKind, config: &EndpointConfig| build_model_api(kind, config.clone()))
}

use super::declaration::EndpointInfo;
use super::model_settings::RouteConfig;
use super::route::{AutoRouteProvider, Credential, Endpoint};
use super::selection::{ModelSelection, ModelSelectionPath};

#[derive(Clone)]
pub struct ModelEntry {
    config: EndpointConfig,
    pub info: EndpointInfo,
    model: String,
    /// 注册时校验过的能力声明：只有声明过的值，不再从别处兜底
    capabilities: ModelCapabilities,
}

impl ModelEntry {
    /// 注册时用的规范模型名
    pub fn model(&self) -> &str {
        &self.model
    }
}

#[derive(Clone)]
pub struct Catalog {
    entries: HashMap<String, ModelEntry>,
    /// 规范化选择串（`<端点 id>/<模型>`）→ entries 的键：带前缀的输入一次查到条目。
    /// 模型 id 可以含 `/`，端点 id 不含，所以左边的端点 id 与模型部分按第一个 `/` 分开
    selection_keys: HashMap<String, String>,
    /// 配置注册的端点（按配置里的顺序；auto 与「指定某家」的候选就是它们）
    endpoints: Vec<(EndpointConfig, EndpointInfo)>,
    /// 这一版的默认选择（`[agent].model` 解析出来的）。它跟着路由表一起被热重载
    /// 整份换掉，所以改了配置下一轮交回的就是另一个对象
    pub(crate) default_selection: Option<ModelSelection>,
    /// 具名路由：路由名 → 它包住的端点（按配置里的顺序）
    pub(crate) routes: BTreeMap<String, RouteConfig>,
    /// 第一个成功注册的模型；默认模型未命中时稳定回退到它
    fallback_key: Option<String>,
    factory: Arc<dyn ModelApiFactory>,
}

impl Catalog {
    pub fn empty() -> Self {
        Self {
            entries: HashMap::new(),
            selection_keys: HashMap::new(),
            endpoints: Vec::new(),
            default_selection: None,
            routes: BTreeMap::new(),
            fallback_key: None,
            factory: default_factory(),
        }
    }

    pub fn from_endpoints(endpoints: Vec<(EndpointConfig, EndpointInfo)>) -> Result<Self, String> {
        Self::from_endpoints_with(endpoints, default_factory())
    }

    /// 同 from_endpoints，模型实现由调用方给的造法提供：测试可以给一个现成的
    /// 假实现（闭包直接当造法，见 ModelApiFactory）。
    ///
    /// 每个 EndpointInfo 的模型映射到同一份 EndpointConfig 模板；模型名按 API
    /// 使用的规范名去重；同名模型来自多个端点时拒绝构建，避免静默覆盖。
    pub fn from_endpoints_with(
        endpoints: Vec<(EndpointConfig, EndpointInfo)>,
        factory: Arc<dyn ModelApiFactory>,
    ) -> Result<Self, String> {
        let mut entries: HashMap<String, ModelEntry> = HashMap::new();
        let mut selection_keys: HashMap<String, String> = HashMap::new();
        let mut fallback_key = None;
        for (config, info) in &endpoints {
            for m in &info.models {
                let model = m.id().to_string();
                let key = normalize_model(&model);
                if let Some(existing) = entries.get(&key) {
                    return Err(format!(
                        "模型 '{key}' 重复注册：provider '{}' 的 '{}' 与 provider '{}' 的 '{}' 冲突",
                        existing.info.id, existing.model, info.id, model
                    ));
                }
                // 能力必填：整块没写、或窗口/输出上限为 0 都是配置错，按模型点名
                let Some(capabilities) = m.capabilities.clone() else {
                    return Err(format!(
                        "模型 '{model}'（端点 '{}'）缺能力声明：capabilities 没写",
                        info.id
                    ));
                };
                let missing = missing_capability(&capabilities);
                if !missing.is_empty() {
                    return Err(format!(
                        "模型 '{model}'（端点 '{}'）的能力声明缺项：{}",
                        info.id,
                        missing.join("、")
                    ));
                }
                fallback_key.get_or_insert_with(|| key.clone());
                selection_keys.insert(format!("{}/{}", info.id, key), key.clone());
                entries.insert(
                    key,
                    ModelEntry {
                        config: config.clone(),
                        info: info.clone(),
                        model,
                        capabilities,
                    },
                );
            }
        }
        Ok(Self {
            entries,
            selection_keys,
            endpoints,
            default_selection: None,
            routes: BTreeMap::new(),
            fallback_key,
            factory,
        })
    }

    /// 装上这一版的默认选择（`[agent].model` 解析出来的那一条）
    pub fn with_default_selection(mut self, selection: Option<ModelSelection>) -> Self {
        self.default_selection = selection;
        self
    }

    /// 装上这一版的具名路由表（`[routes.<name>]`）
    pub fn with_routes(mut self, routes: BTreeMap<String, RouteConfig>) -> Self {
        self.routes = routes;
        self
    }

    pub fn default_selection(&self) -> Option<&ModelSelection> {
        self.default_selection.as_ref()
    }

    /// 空模型名回退默认模型。除裸模型名外也认 `<端点 id>/<模型>`——清单里的选择串
    /// 可以原样发回来；带错端点前缀的串不认（选择索引查不到就只按裸名查）
    pub fn resolve(&self, model: &str) -> Option<&ModelEntry> {
        if model.is_empty() {
            return self.resolve_default();
        }
        let normalized = normalize_model(model);
        let key = self.selection_keys.get(&normalized).unwrap_or(&normalized);
        self.entries.get(key)
    }

    /// 为一个 Turn 构造 Provider。模型、温度和思考档位在这里一次性写入
    /// EndpointConfig；该 ModelApi 随这个 Turn 的生命周期存在。
    ///
    /// 生成参数按值收（温度 + 思考档位），不收会话说给模型的那份配置——
    /// 那是上层的东西，provider 只认自己这一层的输入
    pub fn resolve_route(
        &self,
        model: &str,
        temperature: Option<f32>,
        thinking: Option<&str>,
    ) -> Result<(String, Arc<dyn ModelApi>), String> {
        let requested = if model.is_empty() {
            "（未配置模型）"
        } else {
            model
        };
        let entry = self
            .resolve(model)
            .ok_or_else(|| format!("模型 '{requested}' 未注册（无对应端点）"))?;
        let config = entry
            .config
            .clone()
            .for_turn(entry.model.clone(), temperature, thinking);
        Ok((
            entry.model.clone(),
            self.factory.build(entry.info.protocol, &config),
        ))
    }

    /// 这一轮交给内核的 provider 对象：模型 + 全局供应商选择一起定。
    ///
    /// - 缺省：声明该模型的端点，包上它的 id（自报家门要知道名字）
    /// - `"auto"`：配置注册的每一家包成一个 `AutoRouteProvider`（按顺序试，失败换
    ///   下一家；每家都用本轮请求的那个模型）
    /// - 某个端点 id：固定那一家，失败不换
    ///
    /// 交了哪一家是装配的事——内核拿到的始终是一个 `ModelApi`
    ///
    /// 返回（端点 id, 模型名, 这一轮的协议适配器）
    pub fn resolve_turn(
        &self,
        model: &str,
        temperature: Option<f32>,
        thinking: Option<&str>,
        prompt_cache_key: Option<&str>,
    ) -> Result<(String, String, Arc<dyn ModelApi>), String> {
        // 显式点了模型名（或这一版没配选择）：按模型名找声明它的端点
        if !model.trim().is_empty() {
            return self.resolve_by_model(model, temperature, thinking, prompt_cache_key);
        }
        // 没点模型名：走这一版的默认选择（`[agent].model` 解析出来的那一条）
        match self.default_selection.clone() {
            Some(selection) => {
                self.resolve_selection(&selection, temperature, thinking, prompt_cache_key)
            }
            None => self.resolve_by_model(model, temperature, thinking, prompt_cache_key),
        }
    }

    /// 按模型名交对象：声明该模型的端点，包上它的 id（自报家门要知道名字）
    fn resolve_by_model(
        &self,
        model: &str,
        temperature: Option<f32>,
        thinking: Option<&str>,
        prompt_cache_key: Option<&str>,
    ) -> Result<(String, String, Arc<dyn ModelApi>), String> {
        let requested = if model.is_empty() {
            "（未配置模型）"
        } else {
            model
        };
        let entry = self
            .resolve(model)
            .ok_or_else(|| format!("模型 '{requested}' 未注册（无对应端点）"))?;
        let turn_model = entry.model.clone();
        let config = entry
            .config
            .clone()
            .for_turn(turn_model.clone(), temperature, thinking)
            .with_prompt_cache_key(prompt_cache_key);
        let api: Arc<dyn ModelApi> = Arc::new(Endpoint {
            id: entry.info.id.clone(),
            base_url: entry.info.base_url.clone(),
            credential: credential_of(&entry.info),
            api: self.factory.build(entry.info.protocol, &config),
        });
        Ok((entry.info.id.clone(), turn_model, api))
    }

    /// 按选择交对象：`Endpoint(id)` 固定那一家，`Route(name)` 打包成
    /// `AutoRouteProvider`（候选 = 该路由列出的端点，顺序不变）
    pub(crate) fn resolve_selection(
        &self,
        selection: &ModelSelection,
        temperature: Option<f32>,
        thinking: Option<&str>,
        prompt_cache_key: Option<&str>,
    ) -> Result<(String, String, Arc<dyn ModelApi>), String> {
        let entry = self
            .resolve(&selection.model)
            .ok_or_else(|| format!("模型 '{}' 未注册（无对应端点）", selection.model))?;
        let turn_model = entry.model.clone();
        match &selection.path {
            ModelSelectionPath::Endpoint(id) => {
                let (config, info) = self.endpoint_route(id)?;
                if !info
                    .models
                    .iter()
                    .any(|m| normalize_model(m.id()) == normalize_model(&turn_model))
                {
                    return Err(format!(
                        "端点 '{id}' 没声明模型 '{turn_model}'（它声明的是：{}）",
                        info.models
                            .iter()
                            .map(|m| m.id())
                            .collect::<Vec<_>>()
                            .join("、")
                    ));
                }
                let config = config
                    .clone()
                    .for_turn(turn_model.clone(), temperature, thinking)
                    .with_prompt_cache_key(prompt_cache_key);
                let api: Arc<dyn ModelApi> = Arc::new(Endpoint {
                    id: info.id.clone(),
                    base_url: info.base_url.clone(),
                    credential: credential_of(info),
                    api: self.factory.build(entry.info.protocol, &config),
                });
                Ok((id.clone(), turn_model, api))
            }
            ModelSelectionPath::Route(name) => {
                let route = self
                    .routes
                    .get(name)
                    .ok_or_else(|| self.unknown_path(name))?;
                if route.endpoints.is_empty() {
                    return Err(format!("路由 '{name}' 没列端点"));
                }
                let mut candidates: Vec<(String, Arc<dyn ModelApi>)> =
                    Vec::with_capacity(route.endpoints.len());
                for id in &route.endpoints {
                    let (config, info) = self.endpoint_route(id)?;
                    candidates.push((
                        info.id.clone(),
                        self.factory.build(
                            info.protocol,
                            &config
                                .clone()
                                .for_turn(turn_model.clone(), temperature, thinking)
                                .with_prompt_cache_key(prompt_cache_key),
                        ),
                    ));
                }
                let api: Arc<dyn ModelApi> = Arc::new(AutoRouteProvider::new(candidates));
                Ok((name.clone(), turn_model, api))
            }
        }
    }

    /// 按端点 id 找注册的端点（找不到就把可用的路由/端点都点名）
    fn endpoint_route(&self, id: &str) -> Result<&(EndpointConfig, EndpointInfo), String> {
        self.endpoints
            .iter()
            .find(|(_, info)| info.id == id)
            .ok_or_else(|| self.unknown_path(id))
    }

    fn unknown_path(&self, name: &str) -> String {
        let mut available = self.provider_ids();
        available.extend(self.routes.keys().cloned());
        format!(
            "不认识的路由/端点：{name}，可用的是 {}",
            available.join("、")
        )
    }

    /// 一个模型的能力声明：只读注册时校验过的那一份，没有兜底。未注册返回 None
    pub fn capabilities(&self, model: &str) -> Option<ModelCapabilities> {
        self.resolve(model).map(|entry| entry.capabilities.clone())
    }

    /// 配置注册的端点 id（按配置里的顺序）
    pub fn provider_ids(&self) -> Vec<String> {
        self.endpoints
            .iter()
            .map(|(_, info)| info.id.clone())
            .collect()
    }

    /// 没点名模型时的回退：第一个成功注册的模型（顺序稳定）
    fn resolve_default(&self) -> Option<&ModelEntry> {
        self.fallback_key
            .as_ref()
            .and_then(|key| self.entries.get(key))
    }

    pub fn default_entry(&self) -> Option<&ModelEntry> {
        self.resolve_default()
    }

    /// 按 agent 配置解析实际使用的模型名与声明窗口：配置为空串即第一个已注册模型。
    /// 「空串落默认」这一判据只此一家——runtime 出生（fork 也是一次出生）、Turn 路由
    /// 共用，不许各自再写一遍 if is_empty
    pub fn resolve_window<'a>(&'a self, config_model: &'a str) -> (&'a str, Option<u32>) {
        let model = if config_model.is_empty() {
            self.resolve_default()
                .map(|entry| entry.model.as_str())
                .unwrap_or("")
        } else {
            config_model
        };
        (model, self.context_budget_tokens(model))
    }

    /// 全部可路由模型的选择串（`<端点 id>/<模型>`，/model 命令列出）；按串排序
    pub fn list_models(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .entries
            .values()
            .map(|entry| format!("{}/{}", entry.info.id, entry.model))
            .collect();
        names.sort();
        names
    }

    /// 模型声明的上下文窗口（未注册返回 None）。
    pub fn context_budget_tokens(&self, model: &str) -> Option<u32> {
        self.resolve(model)
            .map(|entry| entry.capabilities.context_window)
    }

    /// 端点数量（reload 摘要用；按 provider id 去重）
    pub fn provider_count(&self) -> usize {
        self.entries
            .values()
            .map(|e| e.info.id.as_str())
            .collect::<std::collections::HashSet<_>>()
            .len()
    }
}

/// 能力里不能缺的项：窗口与输出上限必须写正数（窗口 0 = 什么都装不下，输出 0 =
/// 发不出请求）；不满足就点名是哪一项，不用默认值补齐
fn missing_capability(capabilities: &ModelCapabilities) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if capabilities.context_window == 0 {
        missing.push("context_window");
    }
    if capabilities.max_output == 0 {
        missing.push("max_output");
    }
    missing
}

/// 端点配置里的凭据二选一：明文 key 非空就用它，否则取 env_key 指的环境变量名；
/// 两者都没有 = 这一家不要鉴权（`Inline("")`，ollama / vLLM 那档）
fn credential_of(info: &EndpointInfo) -> Credential {
    match info.api_key.as_deref().filter(|key| !key.is_empty()) {
        Some(key) => Credential::Inline(key.to_string()),
        None => match info.env_key.as_deref().filter(|name| !name.is_empty()) {
            Some(name) => Credential::Env(name.to_string()),
            None => Credential::Inline(String::new()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::catalog::declaration::{ModelInfo, test_model};
    use wem_agent_core::model::GenerationEvent;

    fn config() -> EndpointConfig {
        EndpointConfig::default()
    }

    fn info(id: &str, models: Vec<ModelInfo>) -> EndpointInfo {
        let mut info = EndpointInfo::blank(id);
        info.models = models;
        info
    }

    fn registry_error(result: Result<Catalog, String>) -> String {
        match result {
            Ok(_) => panic!("expected registry error"),
            Err(error) => error,
        }
    }

    #[test]
    fn rejects_duplicate_models_across_providers() {
        let error = registry_error(Catalog::from_endpoints(vec![
            (
                config(),
                info("official", vec![test_model("deepseek-v4", None)]),
            ),
            (
                config(),
                info("gateway", vec![test_model("deepseek-v4[1M]", None)]),
            ),
        ]));

        assert!(error.contains("deepseek-v4"));
        assert!(error.contains("official"));
        assert!(error.contains("gateway"));
    }

    #[test]
    fn missing_default_uses_first_registered_model() {
        let registry = Catalog::from_endpoints(vec![(
            config(),
            info(
                "test",
                vec![test_model("first", None), test_model("second", None)],
            ),
        )])
        .expect("registry");

        assert_eq!(
            registry.default_entry().map(|entry| entry.model.as_str()),
            Some("first")
        );
    }

    /// 清单条目是 `<端点 id>/<模型>` 选择串，排序按这个串来
    #[test]
    fn list_models_returns_prefixed_selections_in_sorted_order() {
        let registry = Catalog::from_endpoints(vec![
            (
                config(),
                info(
                    "qwen",
                    vec![test_model("qwen4", None), test_model("qwen3", None)],
                ),
            ),
            (config(), info("GLM", vec![test_model("glm-5.3", None)])),
        ])
        .expect("registry");

        assert_eq!(
            registry.list_models(),
            vec!["GLM/glm-5.3", "qwen/qwen3", "qwen/qwen4"]
        );
    }

    /// 裸模型名与带端点前缀的选择串都认；模型 id 自带 `/` 时前缀只按第一个 `/` 切；
    /// 带错端点前缀的串不认
    #[test]
    fn resolve_accepts_bare_names_and_prefixed_selections() {
        let registry = Catalog::from_endpoints(vec![
            (config(), info("GLM", vec![test_model("glm-5.3", None)])),
            (
                config(),
                info("openrouter", vec![test_model("vendor/model-x", None)]),
            ),
        ])
        .expect("registry");
        assert_eq!(
            registry.resolve("glm-5.3").map(|entry| entry.model()),
            Some("glm-5.3"),
            "裸名"
        );
        assert_eq!(
            registry.resolve("GLM/glm-5.3").map(|entry| entry.model()),
            Some("glm-5.3"),
            "带端点前缀"
        );
        assert_eq!(
            registry
                .resolve("openrouter/vendor/model-x")
                .map(|entry| entry.model()),
            Some("vendor/model-x"),
            "模型 id 自带的 / 不当成分隔符"
        );
        assert_eq!(
            registry
                .resolve("vendor/model-x")
                .map(|entry| entry.model()),
            Some("vendor/model-x"),
            "裸的带 / 模型名"
        );
        assert!(
            registry.resolve("openrouter/glm-5.3").is_none(),
            "端点没声明这个模型：不认"
        );
        assert!(
            registry.resolve("nope/glm-5.3").is_none(),
            "不认识的端点前缀：不认"
        );
    }

    #[test]
    fn normalized_name_finds_model_and_context_budget_tokens() {
        let registry = Catalog::from_endpoints(vec![(
            config(),
            info("test", vec![test_model("deepseek-v4[1M]", Some(1_000_000))]),
        )])
        .expect("registry");
        let (model, _) = registry
            .resolve_route("deepseek-v4", None, None)
            .expect("route");
        assert_eq!(model, "deepseek-v4[1M]");
        assert_eq!(
            registry.context_budget_tokens("deepseek-v4"),
            Some(1_000_000)
        );
        // 能力只读声明：窗口就是声明的那一份，没有「没写就 200k」的兜底
        let capabilities = registry.capabilities("deepseek-v4").expect("能力");
        assert_eq!(capabilities.context_window, 1_000_000);
        assert_eq!(capabilities.max_output, 8_192);
    }

    /// 缺能力就报错：整块没写、窗口或输出上限为 0 都点名是哪个模型、缺哪一项
    #[test]
    fn a_model_without_capabilities_is_rejected_by_name() {
        let bare = ModelInfo {
            id: "bare-model".into(),
            capabilities: None,
        };
        let error = registry_error(Catalog::from_endpoints(vec![(
            config(),
            info("test", vec![bare]),
        )]));
        assert!(error.contains("bare-model"), "{error}");
        assert!(error.contains("capabilities"), "{error}");

        let zero_window = ModelInfo {
            id: "zero-window".into(),
            capabilities: Some(ModelCapabilities {
                context_window: 0,
                max_output: 8_192,
                input: wem_agent_core::model::ModelInput {
                    text: true,
                    image: false,
                },
                reasoning: false,
                thinking_levels: Vec::new(),
                cost: wem_agent_core::model::ModelCost::default(),
            }),
        };
        let error = registry_error(Catalog::from_endpoints(vec![(
            config(),
            info("test", vec![zero_window]),
        )]));
        assert!(error.contains("zero-window"), "{error}");
        assert!(error.contains("context_window"), "{error}");
    }

    /// 路由选择：候选 = 路由列出的端点（顺序不变），第一家失败就换下一家，
    /// 成功的那家报自己的名字
    #[tokio::test]
    async fn a_route_selection_yields_an_auto_route_over_its_endpoints_in_order() {
        use wem_agent_core::model::vocabulary::ModelMessage;
        use wem_agent_core::model::{EndpointConfig, GenerationStream, ModelApi, ModelApiError};

        /// 按端点配置的 base_url 分派：坏的那家直接失败，好的那家回一句话
        struct ByEndpoint;

        struct Stub(Result<&'static str, &'static str>);

        #[async_trait::async_trait]
        impl ModelApi for Stub {
            async fn stream_generation(
                &self,
                _system: &str,
                _messages: &[ModelMessage],
                _tools: &[wem_agent_core::model::ToolDef],
            ) -> Result<GenerationStream, ModelApiError> {
                // 与 complete_generation 同一口径：坏的那家失败、好的那家回一句话——
                // auto 的「谁服务的」要建流才知道，替身得能建流
                let text = self
                    .0
                    .map(str::to_string)
                    .map_err(|reason| ModelApiError::Network(reason.to_string()))?;
                Ok(GenerationStream::new(Box::pin(futures::stream::once(
                    async { Ok(GenerationEvent::TextDelta { text }) },
                ))))
            }

            async fn complete_generation(
                &self,
                _system: &str,
                _messages: &[ModelMessage],
                _tools: &[wem_agent_core::model::ToolDef],
            ) -> Result<String, ModelApiError> {
                self.0
                    .map(str::to_string)
                    .map_err(|reason| ModelApiError::Network(reason.to_string()))
            }
        }

        impl ModelApiFactory for ByEndpoint {
            fn build(
                &self,
                _kind: wem_agent_core::model::ModelApiKind,
                config: &EndpointConfig,
            ) -> Arc<dyn ModelApi> {
                Arc::new(if config.base_url.contains("broken") {
                    Stub(Err("broken endpoint"))
                } else {
                    Stub(Ok("hello"))
                })
            }
        }

        let endpoint = |id: &str, base_url: &str, model: &str| {
            let mut info = info(id, vec![test_model(model, None)]);
            info.base_url = base_url.to_string();
            (
                EndpointConfig {
                    base_url: base_url.to_string(),
                    ..config()
                },
                info,
            )
        };
        let registry = Catalog::from_endpoints_with(
            vec![
                endpoint("broken-one", "https://broken.invalid", "m-a"),
                endpoint("healthy-one", "https://healthy.invalid", "m-b"),
            ],
            Arc::new(ByEndpoint),
        )
        .expect("registry");

        let mut routes = BTreeMap::new();
        routes.insert(
            "auto".to_string(),
            crate::agent::catalog::model_settings::RouteConfig {
                endpoints: vec!["broken-one".to_string(), "healthy-one".to_string()],
            },
        );
        let routed = registry
            .clone()
            .with_routes(routes)
            .with_default_selection(Some(ModelSelection {
                path: ModelSelectionPath::Route("auto".to_string()),
                model: "m-a".to_string(),
            }));
        let (endpoint, model, api) = routed.resolve_turn("", None, None, None).expect("路由选择");
        assert_eq!((endpoint.as_str(), model.as_str()), ("auto", "m-a"));
        // 第一家（broken-one）失败，按配置顺序换第二家（healthy-one）；
        // 交回的 endpoint 是路由名，真正服务的那一家由流自己带
        let stream = api.stream_generation("s", &[], &[]).await.expect("建流");
        assert_eq!(
            stream.endpoint(),
            Some("healthy-one"),
            "流要报出真正服务的那一家"
        );
        assert_eq!(stream.finish().await.unwrap().text, "hello");
    }

    /// 端点选择：固定那一家，交回的 endpoint 就是那个端点 id
    #[tokio::test]
    async fn an_endpoint_selection_pins_that_endpoint() {
        use wem_agent_core::model::vocabulary::ModelMessage;
        use wem_agent_core::model::{EndpointConfig, GenerationStream, ModelApi, ModelApiError};

        struct Fixed;

        #[async_trait::async_trait]
        impl ModelApi for Fixed {
            async fn stream_generation(
                &self,
                _system: &str,
                _messages: &[ModelMessage],
                _tools: &[wem_agent_core::model::ToolDef],
            ) -> Result<GenerationStream, ModelApiError> {
                // 流式给一段固定文本：auto 的「谁服务的」要建流才知道，替身得能建流
                Ok(GenerationStream::new(Box::pin(futures::stream::once(
                    async {
                        Ok(GenerationEvent::TextDelta {
                            text: "hello".to_string(),
                        })
                    },
                ))))
            }

            async fn complete_generation(
                &self,
                _system: &str,
                _messages: &[ModelMessage],
                _tools: &[wem_agent_core::model::ToolDef],
            ) -> Result<String, ModelApiError> {
                Ok("ok".to_string())
            }
        }

        impl ModelApiFactory for Fixed {
            fn build(
                &self,
                _: wem_agent_core::model::ModelApiKind,
                _: &EndpointConfig,
            ) -> Arc<dyn ModelApi> {
                Arc::new(Fixed)
            }
        }

        let endpoint = |id: &str, model: &str| {
            (
                EndpointConfig::default(),
                info(id, vec![test_model(model, None)]),
            )
        };
        let registry = Catalog::from_endpoints_with(
            vec![endpoint("openai", "gpt-x"), endpoint("gateway", "gw-model")],
            Arc::new(Fixed),
        )
        .expect("registry");
        let pinned = registry.with_default_selection(Some(ModelSelection {
            path: ModelSelectionPath::Endpoint("gateway".to_string()),
            model: "gw-model".to_string(),
        }));
        let (endpoint, model, _api) = pinned.resolve_turn("", None, None, None).expect("端点选择");
        assert_eq!((endpoint.as_str(), model.as_str()), ("gateway", "gw-model"));
    }
}
