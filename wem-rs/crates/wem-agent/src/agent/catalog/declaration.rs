//! 端点声明 — provider 的输入词汇：协议族、模型条目与端点本身。
//!
//! 配置文件里 [agent].providers 的那一份（形状由前端渲染表单）在 wem-protocol 的
//! settings/provider，daemon 读文件后转成这里的一份。本模块只认「已声明的端点」，
//! 不认识 wem.json、也不认识全局 agent 配置。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

// 协议种类（ModelApiKind）与模型名规范化属于 provider 的词汇：端点声明只引用
// 它们，不改写它们的定义，也不再转出一份别名
use wem_agent_core::model::{ModelCapabilities, ModelCost, ModelInput, ThinkingLevel};
use wem_provider::{ModelApiKind, normalize_model};

use super::route::Credential;

// ─── 模型条目（models 列表元素）──────────────────────────────

/// 端点可用模型的声明：id + 能力。
///
/// 能力必填：写配置时没写（None）到注册（Catalog::from_endpoints）就按模型点名
/// 报错，不给默认值——「没声明」不许冒充成某档能力。发现接口拉回来的名单只带
/// 名字、不带能力，只是候选，保存前必须在表单里补齐能力
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    #[serde(default)]
    pub capabilities: Option<ModelCapabilities>,
    /// 模型自己的默认思考档；None = 跟随端点、全局。注册时校验它落在能力的
    /// thinking_levels 里
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<ThinkingLevel>,
}

impl ModelInfo {
    pub fn id(&self) -> &str {
        &self.id
    }
}

// ─── EndpointInfo（纯数据，serde 可序列化）─────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EndpointInfo {
    /// provider id（"glm"/"deepseek"/...），配置与切换命令用
    pub id: String,
    pub name: String,
    pub base_url: String,
    pub protocol: ModelApiKind,
    /// 明文 API key（个人本地用方便，优先级高于 env_key）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// API key 的环境变量名（敏感信息不进配置文件）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_key: Option<String>,
    /// 这个端点的模型默认用哪一档思考；None = 跟随全局。模型不支持的档在生效时
    /// 向上夹到最近的可用档
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<ThinkingLevel>,
    /// 思考预算 token（Anthropic 协议 thinking.budget_tokens）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
    /// 最大输出 token（局域覆盖全局 max_tokens——不同模型输出上限差异大）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// 采样温度（局域覆盖全局温度）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// 额外静态 HTTP headers
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub http_headers: HashMap<String, String>,
    /// header 值来自环境变量（key = header 名，value = 环境变量名）—— 敏感 header 不进配置
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env_http_headers: HashMap<String, String>,
    /// 该端点可用模型（路由表依据；空 = 这个端点暂不参与选择）。同名模型可以声明在多个
    /// 端点上——路由就是在它们之间 failover，端点 id 把同名的那几份分开
    #[serde(default)]
    pub models: Vec<ModelInfo>,
    /// 思考回传用空签名形态（对齐 Pi 的 compat.allowEmptySignature）：
    /// false（默认）时无签名思考块投影成普通文本块（真 Anthropic 拒收无签名
    /// thinking 块）；true 时按 signature:"" 形态保留——适合接受空签名的兼容端点
    #[serde(default)]
    pub allow_empty_signature: bool,
}

impl EndpointInfo {
    /// 一个端点：id、地址、协议。名字缺省就是 id，key 与模型随后经 key / model 补
    pub fn new(id: &str, base_url: &str, protocol: ModelApiKind) -> Self {
        Self {
            name: id.to_string(),
            base_url: base_url.to_string(),
            protocol,
            ..Self::blank(id)
        }
    }

    /// 空白端点（仅 id）——模型拉取探测等场景的构造基座
    pub fn blank(id: &str) -> Self {
        Self {
            id: id.to_string(),
            name: String::new(),
            base_url: String::new(),
            protocol: ModelApiKind::Chat,
            api_key: None,
            env_key: None,
            thinking: None,
            thinking_budget: None,
            max_tokens: None,
            temperature: None,
            http_headers: HashMap::new(),
            env_http_headers: HashMap::new(),
            models: Vec::new(),
            allow_empty_signature: false,
        }
    }

    /// 明文 API key
    pub fn key(mut self, api_key: String) -> Self {
        self.api_key = Some(api_key);
        self
    }

    /// 追加一个纯文本模型。窗口与输出上限必给：预算按它们算，不许默认成某一档；
    /// 不看图、不推理。要别的形状（看图、带思考档位）直接填 ModelInfo
    pub fn model(mut self, id: &str, context_window: u32, max_output: u32) -> Self {
        self.models.push(ModelInfo {
            id: id.to_string(),
            capabilities: Some(ModelCapabilities {
                context_window,
                max_output,
                input: ModelInput {
                    text: true,
                    image: false,
                },
                thinking_levels: Vec::new(),
                cost: ModelCost::default(),
                tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
            }),
            thinking: None,
        });
        self
    }

    /// 该端点全部 vision 模型的 id 集合（normalize 后；构造 Provider 时传入，
    /// 投影层据此决定发图还是降级文字）
    pub fn vision_models(&self) -> std::collections::HashSet<String> {
        self.models
            .iter()
            .filter(|m| {
                m.capabilities
                    .as_ref()
                    .is_some_and(|capabilities| capabilities.input.image)
            })
            .map(|m| normalize_model(m.id()))
            .collect()
    }

    /// 读 API key：优先明文 api_key 字段，其次 env_key 环境变量
    pub fn api_key(&self) -> Option<String> {
        if let Some(k) = &self.api_key
            && !k.is_empty()
        {
            return Some(k.clone());
        }
        self.env_key
            .as_ref()
            .and_then(|k| std::env::var(k).ok())
            .filter(|v| !v.trim().is_empty())
    }

    pub fn headers_hashmap(&self) -> HashMap<String, String> {
        let mut m = self.http_headers.clone();
        for (header, env_var) in &self.env_http_headers {
            if let Ok(val) = std::env::var(env_var)
                && !val.trim().is_empty()
            {
                m.insert(header.clone(), val);
            }
        }
        m
    }

    /// 这一家用哪份凭据（二选一规则只此一处）：明文 api_key 非空就用它，否则 env_key
    /// 非空取那个环境变量名，两者都没有 = 这一家不要鉴权（`Inline("")`，ollama / vLLM 那档）
    pub fn credential(&self) -> Credential {
        match self.api_key.as_deref().filter(|key| !key.is_empty()) {
            Some(key) => Credential::Inline(key.to_string()),
            None => match self.env_key.as_deref().filter(|name| !name.is_empty()) {
                Some(name) => Credential::Env(name.to_string()),
                None => Credential::Inline(String::new()),
            },
        }
    }
}

/// 测试夹具：一个带完整能力声明的模型（窗口按给的来，缺省 200k，其余给常见值）
#[cfg(test)]
pub(crate) fn test_model(id: &str, context_window: Option<u32>) -> ModelInfo {
    ModelInfo {
        id: id.to_string(),
        capabilities: Some(ModelCapabilities {
            context_window: context_window.unwrap_or(200_000),
            max_output: 8_192,
            input: wem_agent_core::model::ModelInput {
                text: true,
                image: false,
            },
            thinking_levels: Vec::new(),
            cost: wem_agent_core::model::ModelCost::default(),
            tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
        }),
        thinking: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// as_str 与 serde 名必须逐字一致（展示层与配置文件用的是同一个名字）
    #[test]
    fn wire_api_names_match_serde() {
        for w in ModelApiKind::ALL {
            assert_eq!(
                serde_json::to_value(w).unwrap(),
                serde_json::json!(w.as_str()),
                "{w:?}"
            );
            assert_eq!(ModelApiKind::from_str_name(w.as_str()), Some(w));
        }
        assert_eq!(ModelApiKind::from_str_name("nonsense"), None);
    }

    #[test]
    fn model_info_carries_declared_capabilities() {
        let full: ModelInfo = serde_json::from_str(
            r#"{"id":"gpt-4o","thinking":"high","capabilities":{"context_window":128000,"max_output":8192,"input":{"text":true,"image":true},"thinking_levels":["low","high"],"cost":{"input_per_million":1.5,"output_per_million":2.0}}}"#,
        )
        .unwrap();
        assert_eq!(full.id(), "gpt-4o");
        assert_eq!(full.thinking, Some(ThinkingLevel::High));
        let capabilities = full.capabilities.as_ref().expect("能力");
        assert_eq!(capabilities.context_window, 128_000);
        assert!(capabilities.input.image);
        assert_eq!(
            capabilities.thinking_levels,
            vec![ThinkingLevel::Low, ThinkingLevel::High]
        );
        // 整块没写：capabilities 是 None，到注册时按模型点名报错
        let bare: ModelInfo = serde_json::from_str(r#"{"id":"glm-4v"}"#).unwrap();
        assert!(bare.capabilities.is_none());
        assert_eq!(bare.thinking, None, "没写默认档 = 跟随");
    }

    #[test]
    fn vision_models_reads_the_declared_input_modalities() {
        // 声明按 normalize 后形态进集合（[1M] 标注不影响能力判断）
        let mut p = EndpointInfo::blank("x");
        p.models = vec![
            ModelInfo {
                id: "gpt-4o[1M]".into(),
                capabilities: Some(ModelCapabilities {
                    context_window: 128_000,
                    max_output: 8_192,
                    input: wem_agent_core::model::ModelInput {
                        text: true,
                        image: true,
                    },
                    thinking_levels: Vec::new(),
                    cost: wem_agent_core::model::ModelCost::default(),
                    tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
                }),
                thinking: None,
            },
            ModelInfo {
                id: "deepseek-v4-flash".into(),
                capabilities: None,
                thinking: None,
            },
        ];
        let vision_set = p.vision_models();
        assert!(vision_set.contains("gpt-4o"));
        assert!(!vision_set.contains("gpt-4o[1M]"));
        // 没声明图片输入的模型不进集合
        assert!(!vision_set.contains("deepseek-v4-flash"));
    }

    #[test]
    fn normalize_model_strips_context_suffix() {
        assert_eq!(
            normalize_model("deepseek-v4-flash[1M]"),
            "deepseek-v4-flash"
        );
        assert_eq!(
            normalize_model("claude-sonnet-4-5[200k]"),
            "claude-sonnet-4-5"
        );
        // 无标注的原样返回
        assert_eq!(normalize_model("deepseek-v4-flash"), "deepseek-v4-flash");
    }

    /// 凭据二选一：明文非空 > env_key 非空 > 不要鉴权（`Inline("")`）
    #[test]
    fn credential_prefers_inline_key_then_env_key_then_no_auth() {
        let mut info = EndpointInfo::blank("glm");
        assert_eq!(info.credential(), Credential::Inline(String::new()));

        info.env_key = Some("GLM_API_KEY".into());
        assert_eq!(info.credential(), Credential::Env("GLM_API_KEY".into()));

        info.api_key = Some("sk-plain".into());
        assert_eq!(
            info.credential(),
            Credential::Inline("sk-plain".into()),
            "明文非空就压过 env_key"
        );
    }
}
