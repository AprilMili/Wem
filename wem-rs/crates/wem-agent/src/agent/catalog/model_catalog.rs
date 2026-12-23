//! 模型目录：类型、从端点声明登记、索引的读法。
//!
//! 从各 EndpointInfo 建出「(端点, 模型) → 端点配置」的表：同一个模型名可以声明在
//! 多个端点上（路由 failover 的前提），端点 id 把同名模型分开。造实例是 factory 的
//! 事：登记表只交出配置模板，不认识具体的协议。
//!
//! 名字怎么在表里落地在 resolve，取这一轮的模型接口在 api，报错文案在 errors。

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use wem_agent_core::model::{ModelApi, ThinkingLevel};
use wem_agent_core::model::{ModelCapabilities, ToolUpdateSupport};
use wem_provider::{
    EndpointConfig, ModelApiFactory, ModelApiKind, build_model_api, normalize_model,
};

use super::declaration::EndpointInfo;
use super::errors::{missing_capability, thinking_declaration_error};
use super::model_settings::RouteConfig;
use super::selection::ModelSelection;
use crate::agent::config::{EffectiveThinking, SessionAgentSettings, resolve_thinking};

/// 默认的造法：按报文种类现造。它只是把 `build_model_api` 包成一个 `ModelApiFactory`
fn default_factory() -> Arc<dyn ModelApiFactory> {
    Arc::new(|kind: ModelApiKind, config: &EndpointConfig| build_model_api(kind, config.clone()))
}

#[derive(Clone)]
pub struct ModelEntry {
    pub(super) config: EndpointConfig,
    pub info: EndpointInfo,
    pub(super) model: String,
    /// 注册时校验过的能力声明：只有声明过的值，不再从别处兜底
    pub(super) capabilities: ModelCapabilities,
    /// 模型自己的默认思考档；None = 跟随端点、全局
    pub(super) thinking: Option<ThinkingLevel>,
}

impl ModelEntry {
    /// 注册时用的规范模型名
    pub fn model(&self) -> &str {
        &self.model
    }
}

/// 一次解析的结果：这一轮用哪个模型（名字与能力按首选条目算）+ 交给内核的接口。
///
/// 交给内核的始终是一个 `ModelApi`；`endpoint` 是自报家门的名字（固定端点与裸模型
/// 是端点 id，路由是路由名）。
pub struct ResolvedTurn {
    pub endpoint: String,
    pub model: String,
    pub capabilities: ModelCapabilities,
    /// 这一轮生效的思考档：要的档、来源层、夹没夹过。名册与自检按同一个合流算，
    /// 接口照 level 发请求
    pub thinking: EffectiveThinking,
    pub api: Arc<dyn ModelApi>,
}

/// 按配置解析出的模型事实：模型名、它声明的窗口、生效的思考档、能选的档。
/// 名册与自检读它，不必为了一次显示去造模型接口
pub struct ModelResolution<'a> {
    pub model: &'a str,
    pub context_window: Option<u32>,
    pub thinking: EffectiveThinking,
    /// 当前模型能选的档：关闭恒在，加上声明支持的
    pub thinking_levels: Vec<ThinkingLevel>,
}

/// 模型清单的一条：选择串 + 这个模型在「会话跟随下层」时的生效档与能选的档。
/// 生效档与取接口那一轮同一个合流（resolve_thinking）：浮层上显示「不设会话档会落哪一档」，
/// 把会话档设成 None 时下一轮发的就是这一档
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    /// 选择串 `<端点 id>/<模型>`
    pub model: String,
    pub thinking: ThinkingLevel,
    /// 能选的档：关闭恒在排头，加上声明支持的
    pub thinking_levels: Vec<ThinkingLevel>,
}

/// 目录里的模型键：端点 id + 归一模型名
type ModelKey = (String, String);

#[derive(Clone)]
pub struct Catalog {
    /// 端点 id → 归一模型名 → 条目。同一个模型名可以出现在多个端点下
    entries: HashMap<String, HashMap<String, ModelEntry>>,
    /// 配置注册的端点（按配置里的顺序；路由的候选与报错里的端点清单都靠它稳定）
    pub(super) endpoints: Vec<(EndpointConfig, EndpointInfo)>,
    /// 这一版的默认选择（`[agent].model` 解析出来的）。它跟着路由表一起被热重载
    /// 整份换掉，所以改了配置下一轮交回的就是另一个对象
    pub(crate) default_selection: Option<ModelSelection>,
    /// 具名路由：路由名 → 它包住的端点（按配置里的顺序）
    pub(crate) routes: BTreeMap<String, RouteConfig>,
    /// 思考档位的全局默认（[agent].thinking）：会话、模型、端点都没指定时用它。
    /// 直接登记端点的调用方（测试、独立装配）没给，就是 off
    thinking_default: ThinkingLevel,
    /// 第一个成功注册的模型；默认模型未命中时稳定回退到它
    fallback: Option<ModelKey>,
    pub(super) factory: Arc<dyn ModelApiFactory>,
}

impl Catalog {
    pub fn empty() -> Self {
        Self {
            entries: HashMap::new(),
            endpoints: Vec::new(),
            default_selection: None,
            routes: BTreeMap::new(),
            thinking_default: ThinkingLevel::Off,
            fallback: None,
            factory: default_factory(),
        }
    }

    pub fn from_endpoints(endpoints: Vec<(EndpointConfig, EndpointInfo)>) -> Result<Self, String> {
        Self::from_endpoints_with(endpoints, default_factory())
    }

    /// 同 from_endpoints，模型实现由调用方给的造法提供：测试可以给一个现成的
    /// 假实现（闭包直接当造法，见 ModelApiFactory）。
    ///
    /// 每个 EndpointInfo 的模型映射到同一份 EndpointConfig 模板，按 `(端点, 归一模型名)`
    /// 登记：同名模型声明在多个端点是合法的（路由在它们之间 failover），同一个端点里
    /// 重复声明同一个模型才是配置错
    pub fn from_endpoints_with(
        endpoints: Vec<(EndpointConfig, EndpointInfo)>,
        factory: Arc<dyn ModelApiFactory>,
    ) -> Result<Self, String> {
        let mut entries: HashMap<String, HashMap<String, ModelEntry>> = HashMap::new();
        let mut endpoint_ids: Vec<&str> = Vec::with_capacity(endpoints.len());
        let mut fallback: Option<ModelKey> = None;
        for (config, info) in &endpoints {
            // 端点 id 是选择串左边那一半：空、带空白、含 "/" 都定位不到它，重复的会互相
            // 顶掉条目——都在注册时点名，不留到取接口那一轮
            let endpoint = info.id.trim();
            if endpoint.is_empty() {
                return Err(
                    "端点缺少 id：选择串 \"<端点或路由>/<模型>\" 靠它定位，每个端点都要写 id"
                        .to_string(),
                );
            }
            if info.id != endpoint {
                return Err(format!(
                    "端点 id '{}' 带首尾空白：选择串里写的是 \"{endpoint}\"",
                    info.id
                ));
            }
            if endpoint.contains('/') {
                return Err(format!(
                    "端点 id '{endpoint}' 含 \"/\"：选择串按第一个 \"/\" 切开，端点 id 里不能有 \"/\""
                ));
            }
            if endpoint_ids.contains(&endpoint) {
                return Err(format!(
                    "端点 id '{endpoint}' 重复：每个端点的 id 要唯一（选择串靠它定位）"
                ));
            }
            endpoint_ids.push(endpoint);
            for m in &info.models {
                let model = m.id().to_string();
                if model.trim().is_empty() {
                    return Err(format!(
                        "端点 '{endpoint}' 里有一条模型声明没写 id（models 列表的每一项都要 id）"
                    ));
                }
                if model.trim() != model {
                    return Err(format!(
                        "模型 id '{model}'（端点 '{endpoint}'）带首尾空白：模型 id 会原样发给 API，写成 \"{}\"",
                        model.trim()
                    ));
                }
                let key = normalize_model(&model);
                let models = entries.entry(endpoint.to_string()).or_default();
                if let Some(existing) = models.get(&key) {
                    return Err(format!(
                        "端点 '{endpoint}' 里模型 '{key}' 重复声明：'{}' 与 '{}' 是同一个模型名（[1M] 这类标注不算数）",
                        existing.model, model
                    ));
                }
                // 能力必填：整块没写、或窗口/输出上限为 0 都是配置错，按模型点名
                let Some(capabilities) = m.capabilities.clone() else {
                    return Err(format!(
                        "模型 '{model}'（端点 '{endpoint}'）缺能力声明：capabilities 整块没写（模型条目必须写明 capabilities）"
                    ));
                };
                let missing = missing_capability(&capabilities);
                if !missing.is_empty() {
                    return Err(format!(
                        "模型 '{model}'（端点 '{endpoint}'）的 capabilities 缺项：{}（窗口与输出上限要写正数）",
                        missing.join("、")
                    ));
                }
                if capabilities.tool_updates == ToolUpdateSupport::AdditionOnly
                    && info.protocol != ModelApiKind::Responses
                {
                    return Err(format!(
                        "模型 '{model}'（端点 '{endpoint}'）声明了 tool_updates = addition_only，但端点协议是 '{}'：addition_only 目前只支持 responses 协议",
                        info.protocol.as_str()
                    ));
                }
                if let Some(reason) = thinking_declaration_error(m) {
                    return Err(format!("模型 '{model}'（端点 '{endpoint}'）的 {reason}"));
                }
                fallback.get_or_insert_with(|| (endpoint.to_string(), key.clone()));
                models.insert(
                    key,
                    ModelEntry {
                        config: config.clone(),
                        info: info.clone(),
                        model,
                        capabilities,
                        thinking: m.thinking,
                    },
                );
            }
        }
        Ok(Self {
            entries,
            endpoints,
            default_selection: None,
            routes: BTreeMap::new(),
            thinking_default: ThinkingLevel::Off,
            fallback,
            factory,
        })
    }

    /// 装上这一版的全局默认思考档（`[agent].thinking`）
    pub fn with_thinking_default(mut self, thinking: ThinkingLevel) -> Self {
        self.thinking_default = thinking;
        self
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

    // ─── 索引的读法 ────────────────────────────────────────────

    /// 端点 id + 归一模型名 → 条目
    pub(super) fn lookup(&self, endpoint: &str, normalized: &str) -> Option<&ModelEntry> {
        self.entries.get(endpoint)?.get(normalized)
    }

    /// 声明了这个归一模型名的端点（按配置里的端点顺序：报错清单与候选顺序都靠它稳定）
    pub(super) fn declaring_endpoints(&self, normalized: &str) -> Vec<&str> {
        self.endpoints
            .iter()
            .filter(|(_, info)| {
                info.models
                    .iter()
                    .any(|declared| normalize_model(declared.id()) == normalized)
            })
            .map(|(_, info)| info.id.as_str())
            .collect()
    }

    pub(super) fn is_endpoint(&self, id: &str) -> bool {
        self.endpoints.iter().any(|(_, info)| info.id == id)
    }

    /// 没点名模型时回退到的第一个注册模型
    pub(super) fn fallback_entry(&self) -> Option<&ModelEntry> {
        let (endpoint, model) = self.fallback.as_ref()?;
        self.lookup(endpoint, model)
    }

    pub fn default_entry(&self) -> Option<&ModelEntry> {
        self.resolve_default().ok()
    }

    /// 配置注册的端点 id（按配置里的顺序）
    pub fn provider_ids(&self) -> Vec<String> {
        self.endpoints
            .iter()
            .map(|(_, info)| info.id.clone())
            .collect()
    }

    /// 端点数量（reload 摘要用）：配置里写了几个端点就是几个，没声明模型的端点也算
    pub fn provider_count(&self) -> usize {
        self.endpoints.len()
    }

    // ─── 配置写法、窗口与清单 ──────────────────────────────────

    /// 一个条目在配置里的写法（会话与子 agent 的 model 字段存的就是它）：全目录只有
    /// 这一家声明这个模型时是裸模型名（与原配置一致，roster 好读）；多家声明同一模型
    /// 时写 `<端点 id>/<模型>`——只有它能唯一指到那一家
    pub fn model_reference(&self, entry: &ModelEntry) -> String {
        let declared = normalize_model(&entry.model);
        if self.declaring_endpoints(&declared).len() > 1 {
            format!("{}/{}", entry.info.id, entry.model)
        } else {
            entry.model.clone()
        }
    }

    /// 配置里「请求的那个模型」的写法：空串 = 这一版默认选择点名的模型（没配就是第一
    /// 个注册模型的名字，再没有就是空串）；其余原样（去首尾空白）。解析失败时回报里的
    /// requested 与界面显示用它
    pub fn requested_name<'a>(&'a self, model: &'a str) -> &'a str {
        let model = model.trim();
        if !model.is_empty() {
            return model;
        }
        self.default_selection
            .as_ref()
            .map(|selection| selection.model.as_str())
            .or_else(|| self.fallback_entry().map(|entry| entry.model.as_str()))
            .unwrap_or("")
    }

    /// 这一条目的生效思考档：会话给的、模型默认、端点默认、全局默认依次取，
    /// 再按这个模型声明的支持集夹取。取接口那一轮与名册、自检都走它
    pub(super) fn thinking_of(
        &self,
        entry: &ModelEntry,
        session: Option<ThinkingLevel>,
    ) -> EffectiveThinking {
        resolve_thinking(
            session,
            entry.thinking,
            entry.info.thinking,
            self.thinking_default,
            &entry.capabilities.thinking_levels,
        )
    }

    /// 按会话级设置解析界面要的那一份：模型名、声明窗口、生效的思考档。
    /// 模型：空串走这一版的默认（`[agent].model` 的选择，没配就退第一个注册的模型），
    /// 其余走与 resolve 同一条规则（`<端点>/<模型>` 或裸模型名）。
    ///
    /// 窗口取解析到的那个端点的声明（路由按首选候选的声明）。解析不了时——没注册、
    /// 或裸模型名被多个端点声明（歧义）——名字回配置里的写法、窗口为 None：界面照实
    /// 显示配置，预算退回全局额度，真正取接口那一轮（resolve_turn）会把同一句报错
    /// 交给人。多命中的裸名不猜，要窗口就得写全名。
    ///
    /// 思考档与取接口那一轮是同一个合流（resolve_thinking）：名册显示的就是本轮真用的。
    /// 模型解不出来时没有声明可依，按「什么都不支持」夹取
    pub fn resolve_window<'a>(&'a self, settings: &'a SessionAgentSettings) -> ModelResolution<'a> {
        match self.resolve(&settings.model) {
            Ok(entry) => ModelResolution {
                model: entry.model(),
                context_window: Some(entry.capabilities.context_window),
                thinking: self.thinking_of(entry, settings.thinking),
                thinking_levels: entry.capabilities.thinking_choices(),
            },
            Err(_) => ModelResolution {
                model: self.requested_name(&settings.model),
                context_window: None,
                thinking: resolve_thinking(
                    settings.thinking,
                    None,
                    None,
                    self.thinking_default,
                    &[],
                ),
                thinking_levels: vec![ThinkingLevel::Off],
            },
        }
    }

    /// 全部可路由模型的选择串（`<端点 id>/<模型>`，/model 命令列出）：同名模型在多个
    /// 端点上就各占一条。按串排序，大小写不敏感——端点 id 大小写混写时，人读到的仍是
    /// 字典序
    pub fn list_models(&self) -> Vec<String> {
        self.model_choices()
            .into_iter()
            .map(|choice| choice.model)
            .collect()
    }

    /// 模型清单（agent.model.list 的每条）：选择串、这个模型在会话跟随下层时的生效档
    /// （模型默认 > 端点默认 > 全局默认，已按支持集夹取）、能选的档
    pub fn model_choices(&self) -> Vec<ModelChoice> {
        let mut choices: Vec<ModelChoice> = self
            .entries
            .values()
            .flat_map(|models| models.values())
            .map(|entry| ModelChoice {
                model: format!("{}/{}", entry.info.id, entry.model),
                thinking: self.thinking_of(entry, None).level,
                thinking_levels: entry.capabilities.thinking_choices(),
            })
            .collect();
        choices.sort_by(|a, b| {
            a.model
                .to_lowercase()
                .cmp(&b.model.to_lowercase())
                .then_with(|| a.model.cmp(&b.model))
        });
        choices
    }

    /// 一个模型的能力声明：只读注册时校验过的那一份，没有兜底。未注册、或裸模型名
    /// 有歧义时返回 None（要窗口就写全名）
    pub fn capabilities(&self, model: &str) -> Option<ModelCapabilities> {
        self.resolve(model)
            .ok()
            .map(|entry| entry.capabilities.clone())
    }

    /// 模型声明的上下文窗口（未注册或裸名有歧义返回 None）。
    pub fn context_budget_tokens(&self, model: &str) -> Option<u32> {
        self.resolve(model)
            .ok()
            .map(|entry| entry.capabilities.context_window)
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::agent::catalog::declaration::{ModelInfo, test_model};
    use crate::agent::catalog::selection::ModelSelectionPath;
    use crate::agent::config::SessionAgentSettings;
    use wem_agent_core::model::ThinkingLevel::{self, High, Low, Medium, Off};

    /// 同名模型声明在两个端点上合法（路由 failover 的前提）：各占一条，清单里两条都
    /// 带端点前缀；裸模型名多命中是歧义，点名两家让人写全名
    #[test]
    fn models_may_be_declared_by_several_endpoints() {
        let registry = Catalog::from_endpoints(vec![
            (
                config(),
                info("official", vec![test_model("deepseek-v4[1M]", None)]),
            ),
            (
                config(),
                info("gateway", vec![test_model("deepseek-v4", None)]),
            ),
        ])
        .expect("同名模型两端点并存");

        assert_eq!(
            registry.list_models(),
            vec!["gateway/deepseek-v4", "official/deepseek-v4[1M]"]
        );
        assert_eq!(
            registry
                .resolve("official/deepseek-v4")
                .map(|entry| (entry.info.id.as_str(), entry.model())),
            Ok(("official", "deepseek-v4[1M]")),
            "写全名就固定那一家的那一份声明"
        );
        assert_eq!(
            registry
                .resolve("gateway/deepseek-v4")
                .map(|entry| entry.model()),
            Ok("deepseek-v4")
        );

        let error = resolve_error(registry.resolve("deepseek-v4"));
        assert!(error.contains("deepseek-v4"), "{error}");
        assert!(error.contains("official"), "{error}");
        assert!(error.contains("gateway"), "{error}");
        assert!(error.contains("请写"), "要点明怎么写全名：{error}");
    }

    /// 同一个端点里重复声明同一个模型（标注不算数）仍是配置错
    #[test]
    fn duplicate_models_within_one_endpoint_are_rejected() {
        let error = registry_error(Catalog::from_endpoints(vec![(
            config(),
            info(
                "official",
                vec![
                    test_model("deepseek-v4", None),
                    test_model("deepseek-v4[1M]", None),
                ],
            ),
        )]));
        assert!(error.contains("official"), "{error}");
        assert!(error.contains("deepseek-v4"), "{error}");
        assert!(error.contains("重复声明"), "{error}");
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

    /// 清单每条带这个模型在会话跟随下层时的生效档（模型默认 > 端点默认 > 全局，已按
    /// 支持集夹取）与能选的档（关闭排头 + 声明支持的）
    #[test]
    fn model_choices_carry_the_effective_thinking_and_the_levels_it_supports() {
        use wem_agent_core::model::{ModelCapabilities, ModelCost, ModelInput};

        let model =
            |id: &str, thinking: Option<ThinkingLevel>, levels: Vec<ThinkingLevel>| ModelInfo {
                id: id.into(),
                thinking,
                capabilities: Some(ModelCapabilities {
                    context_window: 128_000,
                    max_output: 8_192,
                    input: ModelInput {
                        text: true,
                        image: false,
                    },
                    thinking_levels: levels,
                    cost: ModelCost::default(),
                    tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
                }),
            };
        // 端点默认 low；全局默认 medium
        let mut endpoint = info(
            "glm",
            vec![
                // 模型自己的默认档压过端点与全局
                model("m-full", Some(High), vec![Medium, High]),
                // 模型没设默认：端点 low 模型不支持，向上夹到 medium
                model("m-follow", None, vec![Medium, High]),
                // 不思考的模型：端点 low 无处可夹，退成 off，只能选 off
                model("m-none", None, vec![]),
            ],
        );
        endpoint.thinking = Some(Low);
        let registry = Catalog::from_endpoints(vec![(config(), endpoint)])
            .expect("registry")
            .with_thinking_default(Medium);

        let choice = |model: &str, thinking: ThinkingLevel, thinking_levels: Vec<ThinkingLevel>| {
            ModelChoice {
                model: model.into(),
                thinking,
                thinking_levels,
            }
        };
        assert_eq!(
            registry.model_choices(),
            vec![
                choice("glm/m-follow", Medium, vec![Off, Medium, High]),
                choice("glm/m-full", High, vec![Off, Medium, High]),
                choice("glm/m-none", Off, vec![Off]),
            ]
        );
    }

    /// 配置没点名模型时，resolve_window 与 resolve_turn 落在同一个模型上：
    /// 有默认选择（[agent].model）就跟它，哪怕它不是第一个注册的模型——
    /// roster 显示的模型名与预算分母必须是本轮真正用的那个
    #[test]
    fn an_empty_model_follows_the_default_selection_in_window_and_turn_alike() {
        let registry = Catalog::from_endpoints(vec![
            (
                config(),
                info("first", vec![test_model("first-model", Some(8_192))]),
            ),
            (
                config(),
                info("chosen", vec![test_model("chosen-model", Some(1_000_000))]),
            ),
        ])
        .expect("registry")
        .with_default_selection(Some(ModelSelection {
            path: ModelSelectionPath::Endpoint("chosen".into()),
            model: "chosen-model".into(),
        }));

        // 空配置 = 走这一版的默认选择。变量名不叫 config：夹具 config() 在下面还要用
        let session = SessionAgentSettings::default();
        let shown = registry.resolve_window(&session);
        assert_eq!(shown.model, "chosen-model");
        assert_eq!(shown.context_window, Some(1_000_000));
        let resolved = registry
            .resolve_turn("", None, None, None)
            .expect("默认选择");
        assert_eq!(
            resolved.model, shown.model,
            "界面与预算的模型就是本轮用的模型"
        );

        // 没配默认选择才退第一个注册模型
        let bare = Catalog::from_endpoints(vec![(
            config(),
            info("first", vec![test_model("first-model", Some(8_192))]),
        )])
        .expect("registry");
        assert_eq!(bare.resolve_window(&session).model, "first-model");
    }

    /// 思考声明在注册时立住：off 不用写、档位不重复、模型默认档是它声明支持的；
    /// 报错点名端点与模型
    #[test]
    fn malformed_thinking_declarations_are_rejected_by_name() {
        let declared = |thinking_levels: Vec<ThinkingLevel>, thinking| ModelInfo {
            id: "m".into(),
            thinking,
            capabilities: Some(ModelCapabilities {
                context_window: 128_000,
                max_output: 8_192,
                input: wem_agent_core::model::ModelInput {
                    text: true,
                    image: false,
                },
                thinking_levels,
                cost: wem_agent_core::model::ModelCost::default(),
                tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
            }),
        };
        let error_of = |model: ModelInfo| {
            registry_error(Catalog::from_endpoints(vec![(
                config(),
                info("GLM", vec![model]),
            )]))
        };

        let off = error_of(declared(vec![Off, Low], None));
        assert!(off.contains("off") && off.contains("GLM"), "{off}");

        let duplicated = error_of(declared(vec![Low, Low], None));
        assert!(duplicated.contains("low 写了两遍"), "{duplicated}");

        let unsupported = error_of(declared(vec![Low], Some(High)));
        assert!(
            unsupported.contains("默认档是 high") && unsupported.contains("m"),
            "{unsupported}"
        );

        // 立得住的三种：不声明档、声明档、声明档并指定默认
        for model in [
            declared(Vec::new(), None),
            declared(vec![Low, High], None),
            declared(vec![Low, High], Some(High)),
        ] {
            assert!(Catalog::from_endpoints(vec![(config(), info("GLM", vec![model]))]).is_ok());
        }
    }

    /// 缺能力就报错：整块没写、窗口或输出上限为 0 都点名是哪个模型、缺哪一项
    #[test]
    fn a_model_without_capabilities_is_rejected_by_name() {
        let bare = ModelInfo {
            id: "bare-model".into(),
            capabilities: None,
            thinking: None,
        };
        let error = registry_error(Catalog::from_endpoints(vec![(
            config(),
            info("test", vec![bare]),
        )]));
        assert!(error.contains("bare-model"), "{error}");
        assert!(error.contains("capabilities"), "{error}");

        let zero_window = ModelInfo {
            id: "zero-window".into(),
            thinking: None,
            capabilities: Some(ModelCapabilities {
                context_window: 0,
                max_output: 8_192,
                input: wem_agent_core::model::ModelInput {
                    text: true,
                    image: false,
                },
                thinking_levels: Vec::new(),
                cost: wem_agent_core::model::ModelCost::default(),
                tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
            }),
        };
        let error = registry_error(Catalog::from_endpoints(vec![(
            config(),
            info("test", vec![zero_window]),
        )]));
        assert!(error.contains("zero-window"), "{error}");
        assert!(error.contains("context_window"), "{error}");
    }

    /// 端点 id 是选择串左边那一半：空、含 "/"、带空白、重复都当场按 id 点名
    #[test]
    fn malformed_endpoint_ids_are_rejected_by_name() {
        let blank = registry_error(Catalog::from_endpoints(vec![(
            config(),
            info("  ", vec![test_model("m", None)]),
        )]));
        assert!(blank.contains("id"), "{blank}");

        let slash = registry_error(Catalog::from_endpoints(vec![(
            config(),
            info("my/endpoint", vec![test_model("m", None)]),
        )]));
        assert!(slash.contains("my/endpoint"), "{slash}");

        let spaced = registry_error(Catalog::from_endpoints(vec![(
            config(),
            info(" glm ", vec![test_model("m", None)]),
        )]));
        assert!(spaced.contains("首尾空白"), "{spaced}");

        let duplicated = registry_error(Catalog::from_endpoints(vec![
            (config(), info("glm", vec![test_model("m-1", None)])),
            (config(), info("glm", vec![test_model("m-2", None)])),
        ]));
        assert!(
            duplicated.contains("重复") && duplicated.contains("glm"),
            "{duplicated}"
        );
    }

    /// 模型 id 也要立得住：没写 id、带首尾空白的都点名端点
    #[test]
    fn malformed_model_ids_are_rejected_by_name() {
        let blank = registry_error(Catalog::from_endpoints(vec![(
            config(),
            info("glm", vec![test_model("  ", None)]),
        )]));
        assert!(blank.contains("glm"), "{blank}");

        let spaced = registry_error(Catalog::from_endpoints(vec![(
            config(),
            info("glm", vec![test_model(" glm-5 ", None)]),
        )]));
        assert!(spaced.contains("首尾空白"), "{spaced}");
    }

    /// 大小写混写的端点 id 读起来仍是字典序：GLM 排在 deepseek 后面（按字节排会倒过来）
    #[test]
    fn list_models_sorts_case_insensitively() {
        let registry = Catalog::from_endpoints(vec![
            (config(), info("GLM", vec![test_model("glm-5.3", None)])),
            (
                config(),
                info("deepseek", vec![test_model("deepseek-v4", None)]),
            ),
        ])
        .expect("registry");
        assert_eq!(
            registry.list_models(),
            vec!["deepseek/deepseek-v4", "GLM/glm-5.3"]
        );
    }

    /// 端点数量按配置里的端点算：没声明模型的端点也算一个（reload 摘要要跟配置对得上）
    #[test]
    fn provider_count_counts_every_configured_endpoint() {
        let registry = Catalog::from_endpoints(vec![
            (config(), info("glm", vec![test_model("glm-5.3", None)])),
            (config(), info("pending", Vec::new())),
        ])
        .expect("registry");
        assert_eq!(registry.provider_count(), 2);
    }

    /// 同名模型在两个端点上且窗口不同：裸名有歧义，resolve_window 不猜——回写下来的
    /// 名字、窗口 None（要窗口就得写全名）；写全名按那一家的声明取值
    #[test]
    fn resolve_window_requires_a_full_name_when_a_bare_name_is_shared() {
        let registry = Catalog::from_endpoints(vec![
            (
                config(),
                info("official", vec![test_model("deepseek-v4", Some(1_000_000))]),
            ),
            (
                config(),
                info("gateway", vec![test_model("deepseek-v4", Some(200_000))]),
            ),
        ])
        .expect("registry");

        let shown = |model: &str| {
            let config = SessionAgentSettings {
                model: model.to_string(),
                ..SessionAgentSettings::default()
            };
            let shown = registry.resolve_window(&config);
            (shown.model.to_string(), shown.context_window)
        };
        assert_eq!(shown("deepseek-v4"), ("deepseek-v4".to_string(), None));
        assert_eq!(
            shown("official/deepseek-v4"),
            ("deepseek-v4".to_string(), Some(1_000_000))
        );
        assert_eq!(
            shown("gateway/deepseek-v4"),
            ("deepseek-v4".to_string(), Some(200_000))
        );
    }

    /// 配置里存哪个写法：全目录唯一时是裸模型名，多家声明时是 `<端点>/<模型>`
    #[test]
    fn model_reference_is_bare_when_unique_and_prefixed_when_shared() {
        let registry = Catalog::from_endpoints(vec![
            (
                config(),
                info(
                    "official",
                    vec![test_model("shared", None), test_model("only-here", None)],
                ),
            ),
            (config(), info("gateway", vec![test_model("shared", None)])),
        ])
        .expect("registry");
        let shared = registry.resolve("gateway/shared").expect("全名");
        assert_eq!(registry.model_reference(shared), "gateway/shared");
        let unique = registry.resolve("only-here").expect("裸名");
        assert_eq!(registry.model_reference(unique), "only-here");
    }

    /// addition_only 只由 Responses 实现：其他协议声明它必须在注册期点名拒绝，
    /// 不许静默当 none 用
    #[test]
    fn addition_only_is_rejected_on_non_responses_protocols() {
        let mut model = test_model("m", None);
        model.capabilities.as_mut().expect("能力").tool_updates = ToolUpdateSupport::AdditionOnly;
        for protocol in [ModelApiKind::Chat, ModelApiKind::AnthropicMessages] {
            let mut endpoint = info("ep", vec![model.clone()]);
            endpoint.protocol = protocol;
            let error = registry_error(Catalog::from_endpoints(vec![(config(), endpoint)]));
            assert!(error.contains("addition_only"), "{error}");
            assert!(error.contains("ep"), "{error}");
            assert!(error.contains("m"), "{error}");
            assert!(error.contains(protocol.as_str()), "{error}");
        }
        let mut endpoint = info("resp", vec![model]);
        endpoint.protocol = ModelApiKind::Responses;
        assert!(
            Catalog::from_endpoints(vec![(config(), endpoint)]).is_ok(),
            "Responses 声明 addition_only 合法"
        );
    }
}
