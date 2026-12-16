//! 模型声明与路由表。
//!
//! 从各 EndpointInfo 建出「模型名到端点配置」的路由：模型名 → 走哪条 wire
//! （EndpointConfig 模板）+ 声明的上下文预算。每个 Turn 开始时取一份配置模板，
//! 写入本次模型和会话级生成参数，再交给造法得到这一轮用的 Provider。
//! 造实例是 factory 的事：登记表只交出配置模板，不认识具体的协议。

use std::collections::HashMap;
use std::sync::Arc;

use wem_agent_core::agent::ModelCapabilities;
use wem_agent_core::model_api::{EndpointConfig, ModelApi, ModelApiFactory};
use wem_agent_core::model_api::{WireFactory, normalize_model};

use super::declaration::EndpointInfo;
use super::route::{AUTO_PROVIDER, AutoRouteProvider, Credential, Endpoint, InOrder};

#[derive(Clone)]
pub struct ModelEntry {
    config: EndpointConfig,
    pub info: EndpointInfo,
    model: String,
    /// 注册时校验过的能力声明：只有声明过的值，不再从别处兜底
    capabilities: ModelCapabilities,
}

#[derive(Clone)]
pub struct Catalog {
    entries: HashMap<String, ModelEntry>,
    /// 配置注册的端点（按配置里的顺序；auto 与「指定某家」的候选就是它们）
    endpoints: Vec<(EndpointConfig, EndpointInfo)>,
    /// 这一版的供应商选择：None / `"auto"` / 端点 id。它跟着路由表一起被热重载
    /// 整份换掉，所以改了配置下一轮交回的就是另一个 provider 对象
    provider_choice: Option<String>,
    default_model: String,
    /// 第一个成功注册的模型；默认模型未命中时稳定回退到它
    fallback_key: Option<String>,
    factory: Arc<dyn ModelApiFactory>,
}

impl Catalog {
    pub fn empty() -> Self {
        Self {
            entries: HashMap::new(),
            endpoints: Vec::new(),
            provider_choice: None,
            default_model: String::new(),
            fallback_key: None,
            factory: Arc::new(WireFactory),
        }
    }

    pub fn from_providers(
        providers: Vec<(EndpointConfig, EndpointInfo)>,
        default_model: String,
    ) -> Result<Self, String> {
        Self::from_providers_with(providers, default_model, Arc::new(WireFactory))
    }

    /// 同 from_providers，模型实现由调用方给的造法提供：测试可以给一个现成的
    /// 假实现（闭包直接当造法，见 ModelApiFactory）。
    ///
    /// 每个 EndpointInfo 的模型映射到同一份 EndpointConfig 模板；模型名按 API
    /// 使用的规范名去重；同名模型来自多个端点时拒绝构建，避免静默覆盖。
    pub fn from_providers_with(
        providers: Vec<(EndpointConfig, EndpointInfo)>,
        default_model: String,
        factory: Arc<dyn ModelApiFactory>,
    ) -> Result<Self, String> {
        let mut entries: HashMap<String, ModelEntry> = HashMap::new();
        let mut fallback_key = None;
        for (config, info) in &providers {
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
            endpoints: providers,
            provider_choice: None,
            default_model,
            fallback_key,
            factory,
        })
    }

    /// 装上这一版的全局供应商选择（`None` / `"auto"` / 端点 id）：装配链从
    /// `[agent].provider` 读出来交给它
    pub fn with_provider_choice(mut self, provider: Option<String>) -> Self {
        self.provider_choice = provider;
        self
    }

    /// 空模型名回退默认模型
    pub fn resolve(&self, model: &str) -> Option<&ModelEntry> {
        if model.is_empty() {
            return self.resolve_default();
        }
        self.entries.get(&normalize_model(model))
    }

    /// 为一个 Turn 构造 Provider。模型、温度和思考档位在这里一次性写入
    /// EndpointConfig；该 ModelApi 随这个 Turn 的生命周期存在。
    ///
    /// 生成参数按值收（温度 + 思考档位），不收会话说给模型的那份配置——
    /// 那是上层的东西，provider 只认自己这一层的输入
    pub fn resolve_route(
        &self,
        model: &str,
        temperature: f32,
        thinking: Option<&str>,
    ) -> Result<(String, Arc<dyn ModelApi>), String> {
        let requested = if model.is_empty() {
            self.default_model.as_str()
        } else {
            model
        };
        let entry = self
            .resolve(model)
            .ok_or_else(|| format!("模型 '{requested}' 未注册（无对应 provider 端点）"))?;
        let config = entry
            .config
            .clone()
            .for_turn(entry.model.clone(), temperature, thinking);
        Ok((entry.model.clone(), self.factory.build(&config)))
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
        temperature: f32,
        thinking: Option<&str>,
    ) -> Result<(String, String, Arc<dyn ModelApi>), String> {
        let requested = if model.is_empty() {
            self.default_model.as_str()
        } else {
            model
        };
        let entry = self
            .resolve(model)
            .ok_or_else(|| format!("模型 '{requested}' 未注册（无对应 provider 端点）"))?;
        let turn_model = entry.model.clone();
        let choice = self
            .provider_choice
            .as_deref()
            .map(str::trim)
            .filter(|choice| !choice.is_empty());
        let endpoint = match choice {
            None => entry.info.id.clone(),
            Some(choice) => choice.to_string(),
        };
        let api: Arc<dyn ModelApi> = match choice {
            None => Arc::new(Endpoint {
                id: entry.info.id.clone(),
                base_url: entry.info.base_url.clone(),
                credential: credential_of(&entry.info),
                api: self.factory.build(&entry.config.clone().for_turn(
                    turn_model.clone(),
                    temperature,
                    thinking,
                )),
            }),
            Some(AUTO_PROVIDER) => {
                let routes: Vec<(String, Arc<dyn ModelApi>)> = self
                    .endpoints
                    .iter()
                    .map(|(config, info)| {
                        (
                            info.id.clone(),
                            self.factory.build(&config.clone().for_turn(
                                turn_model.clone(),
                                temperature,
                                thinking,
                            )),
                        )
                    })
                    .collect();
                if routes.is_empty() {
                    return Err(
                        "供应商 auto：配置里一家端点都没有（[agent].endpoints 是空的）".into(),
                    );
                }
                Arc::new(AutoRouteProvider::new(routes, Arc::new(InOrder)))
            }
            Some(id) => {
                let (config, info) = self
                    .endpoints
                    .iter()
                    .find(|(_, info)| info.id == id)
                    .ok_or_else(|| {
                        format!(
                            "供应商 '{id}' 未注册；可用的有：{}（或 auto）",
                            self.provider_ids().join("、")
                        )
                    })?;
                Arc::new(Endpoint {
                    id: info.id.clone(),
                    base_url: info.base_url.clone(),
                    credential: credential_of(info),
                    api: self.factory.build(&config.clone().for_turn(
                        turn_model.clone(),
                        temperature,
                        thinking,
                    )),
                })
            }
        };
        Ok((endpoint, turn_model, api))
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

    /// 回退链：default_model 命中 → 否则第一个注册模型（顺序稳定）
    fn resolve_default(&self) -> Option<&ModelEntry> {
        self.entries
            .get(&normalize_model(&self.default_model))
            .or_else(|| {
                self.fallback_key
                    .as_ref()
                    .and_then(|key| self.entries.get(key))
            })
    }

    pub fn default_entry(&self) -> Option<&ModelEntry> {
        self.resolve_default()
    }

    pub fn default_model(&self) -> &str {
        &self.default_model
    }

    /// 按 agent 配置解析实际使用的模型名与声明窗口：配置为空串即默认模型。
    /// 「空串落默认」这一判据只此一家——runtime 出生、快照恢复、Turn 路由
    /// 共用，不许各自再写一遍 if is_empty
    pub fn resolve_window<'a>(&'a self, config_model: &'a str) -> (&'a str, Option<u32>) {
        let model = if config_model.is_empty() {
            self.default_model()
        } else {
            config_model
        };
        (model, self.context_budget(model))
    }

    /// 全部可路由模型名（/model 命令列出）
    pub fn list_models(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .entries
            .values()
            .map(|entry| entry.model.clone())
            .collect();
        names.sort();
        names
    }

    /// 模型声明的上下文窗口（未注册返回 None）。
    pub fn context_budget(&self, model: &str) -> Option<u32> {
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
    use crate::agent::endpoints::declaration::{ModelInfo, test_model};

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
        let error = registry_error(Catalog::from_providers(
            vec![
                (
                    config(),
                    info("official", vec![test_model("deepseek-v4", None)]),
                ),
                (
                    config(),
                    info("gateway", vec![test_model("deepseek-v4[1M]", None)]),
                ),
            ],
            "deepseek-v4".into(),
        ));

        assert!(error.contains("deepseek-v4"));
        assert!(error.contains("official"));
        assert!(error.contains("gateway"));
    }

    #[test]
    fn missing_default_uses_first_registered_model() {
        let registry = Catalog::from_providers(
            vec![(
                config(),
                info(
                    "test",
                    vec![test_model("first", None), test_model("second", None)],
                ),
            )],
            "missing".into(),
        )
        .expect("registry");

        assert_eq!(
            registry.default_entry().map(|entry| entry.model.as_str()),
            Some("first")
        );
    }

    #[test]
    fn normalized_name_finds_model_and_context_budget() {
        let registry = Catalog::from_providers(
            vec![(
                config(),
                info("test", vec![test_model("deepseek-v4[1M]", Some(1_000_000))]),
            )],
            "deepseek-v4".into(),
        )
        .expect("registry");
        let (model, _) = registry
            .resolve_route("deepseek-v4", 0.3, None)
            .expect("route");
        assert_eq!(model, "deepseek-v4[1M]");
        assert_eq!(registry.context_budget("deepseek-v4"), Some(1_000_000));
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
        let error = registry_error(Catalog::from_providers(
            vec![(config(), info("test", vec![bare]))],
            "bare-model".into(),
        ));
        assert!(error.contains("bare-model"), "{error}");
        assert!(error.contains("capabilities"), "{error}");

        let zero_window = ModelInfo {
            id: "zero-window".into(),
            capabilities: Some(ModelCapabilities {
                context_window: 0,
                max_output: 8_192,
                input: wem_agent_core::agent::ModelInput {
                    text: true,
                    image: false,
                },
                reasoning: false,
                thinking_levels: Vec::new(),
                cost: wem_agent_core::agent::ModelCost::default(),
            }),
        };
        let error = registry_error(Catalog::from_providers(
            vec![(config(), info("test", vec![zero_window]))],
            "zero-window".into(),
        ));
        assert!(error.contains("zero-window"), "{error}");
        assert!(error.contains("context_window"), "{error}");
    }

    /// auto 把注册的每一家都包进去：第一家失败就换下一家，成功的那家报自己的名字；
    /// 指定某家只有那一家，失败不换
    #[tokio::test]
    async fn auto_choice_tries_each_registered_endpoint_and_a_pinned_one_never_switches() {
        use wem_agent_core::model_api::{
            EndpointConfig, GenerationStream, ModelApi, ModelApiError,
        };
        use wem_agent_core::vocabulary::ProtocolMessage;

        /// 按端点配置的 base_url 分派：坏的那家直接失败，好的那家回一句话
        struct ByEndpoint;

        struct Stub(Result<&'static str, &'static str>);

        #[async_trait::async_trait]
        impl ModelApi for Stub {
            async fn stream_generation(
                &self,
                _system: &str,
                _messages: &[ProtocolMessage],
                _tools: &[wem_agent_core::model_api::ToolDef],
            ) -> Result<GenerationStream, ModelApiError> {
                Err(ModelApiError::Network("stream stub".into()))
            }

            async fn complete_generation(
                &self,
                _system: &str,
                _messages: &[ProtocolMessage],
                _tools: &[wem_agent_core::model_api::ToolDef],
            ) -> Result<String, ModelApiError> {
                self.0
                    .map(str::to_string)
                    .map_err(|reason| ModelApiError::Network(reason.to_string()))
            }
        }

        impl ModelApiFactory for ByEndpoint {
            fn build(&self, config: &EndpointConfig) -> Arc<dyn ModelApi> {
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
        let registry = Catalog::from_providers_with(
            vec![
                endpoint("broken-one", "https://broken.invalid", "m-a"),
                endpoint("healthy-one", "https://healthy.invalid", "m-b"),
            ],
            "m-a".to_string(),
            Arc::new(ByEndpoint),
        )
        .expect("registry");

        // auto：第一家失败，换第二家
        let auto = registry
            .clone()
            .with_provider_choice(Some(AUTO_PROVIDER.to_string()));
        let (_, _, provider) = auto.resolve_turn("m-a", 0.3, None).expect("auto 路由");
        assert_eq!(
            provider.complete_generation("s", &[], &[]).await.unwrap(),
            "hello"
        );
        assert_eq!(
            provider.name().as_deref(),
            Some("healthy-one"),
            "自报家门报真正服务的那一家"
        );

        // 指定某家：只有那一家，它失败就是失败
        let pinned = registry
            .clone()
            .with_provider_choice(Some("broken-one".to_string()));
        let (_, _, provider) = pinned
            .resolve_turn("m-a", 0.3, None)
            .expect("指定某家应能路由");
        assert_eq!(provider.name().as_deref(), Some("broken-one"));
        assert!(
            provider.complete_generation("s", &[], &[]).await.is_err(),
            "指定的一家失败不换下一家"
        );

        // 不认识的供应商：当场报错并点名可用的
        let unknown = registry.with_provider_choice(Some("nope".to_string()));
        let error = unknown
            .resolve_turn("m-a", 0.3, None)
            .err()
            .expect("不认识的供应商应报错");
        assert!(error.contains("nope"), "{error}");
        assert!(error.contains("healthy-one"), "要点名可用的: {error}");
        assert!(error.contains(AUTO_PROVIDER), "也要提 auto: {error}");
    }
}
