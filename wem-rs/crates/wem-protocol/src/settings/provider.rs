//! Provider 端点配置（对标 Codex model-provider-info）
//!
//! provider 端点定义全在用户配置（wem.json [agent].providers），代码不内置任何
//! provider 表。读 API key 的环境变量兜底也在这里。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

// ─── 协议族 ───────────────────────────────────────────────────

/// Provider 使用的 wire 协议。Wem 多协议（非 Codex 的单协议收敛）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModelApiKind {
    /// OpenAI Chat Completions（/chat/completions）—— glm/deepseek/kimi/qwen/openrouter/ollama
    Chat,
    /// Anthropic Messages（/v1/messages）—— Claude
    AnthropicMessages,
    /// OpenAI Responses（/responses）—— deepseek 默认
    Responses,
}

impl ModelApiKind {
    /// 全部变体（客户端做 ←→ 切换、表单校验用它，别再手抄一份）
    pub const ALL: [ModelApiKind; 3] = [
        ModelApiKind::Chat,
        ModelApiKind::Responses,
        ModelApiKind::AnthropicMessages,
    ];

    /// 线上的名字（= serde 名）。展示层要这个名字，且必须与序列化一致——
    /// 有两处手抄的年代，加了新协议不会有人提醒
    pub fn as_str(self) -> &'static str {
        match self {
            ModelApiKind::Chat => "chat",
            ModelApiKind::Responses => "responses",
            ModelApiKind::AnthropicMessages => "anthropic_messages",
        }
    }

    /// 名字 → 变体（表单读回时用）
    pub fn from_str_name(name: &str) -> Option<Self> {
        ModelApiKind::ALL.into_iter().find(|w| w.as_str() == name)
    }
}

// ─── 动态工具更新档位 ─────────────────────────────────────────

/// 模型声明自己支持哪一档动态工具更新。默认 none（顶层恒为当前表）；
/// addition_only 目前只有 Responses 协议实现，其它协议声明它会在注册时被拒
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolUpdateConfig {
    #[default]
    None,
    AdditionOnly,
}

impl ToolUpdateConfig {
    pub const ALL: [ToolUpdateConfig; 2] = [Self::None, Self::AdditionOnly];

    /// 线上的名字（= serde 名）
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::AdditionOnly => "addition_only",
        }
    }

    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    /// 名字 → 变体（表单读回与校验用）
    pub fn from_str_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|value| value.as_str() == name)
    }
}

// ─── 思考档位（配置文件与报文共用一份词表）─────────────────────

/// 思考档位，由低到高。配置文件里写的与报文里传的是同一份词表（serde 名就是线上名：
/// off / low / medium / high），所以只有这一个枚举：它住 settings，wire 里的字段直接
/// 引用它。内核那一份（ThinkingLevel）是领域对象，由 daemon 在投影里翻过去
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingLevelConfig {
    /// 不思考。不跑模型的名册行（后台任务）也记这一档
    #[default]
    Off,
    Low,
    Medium,
    High,
}

impl ThinkingLevelConfig {
    pub const ALL: [ThinkingLevelConfig; 4] = [
        ThinkingLevelConfig::Off,
        ThinkingLevelConfig::Low,
        ThinkingLevelConfig::Medium,
        ThinkingLevelConfig::High,
    ];

    /// 线上的名字（= serde 名）
    pub fn as_str(self) -> &'static str {
        match self {
            ThinkingLevelConfig::Off => "off",
            ThinkingLevelConfig::Low => "low",
            ThinkingLevelConfig::Medium => "medium",
            ThinkingLevelConfig::High => "high",
        }
    }

    /// 名字 → 变体（表单把文本解析成档位时用）
    pub fn from_str_name(name: &str) -> Option<Self> {
        ThinkingLevelConfig::ALL
            .into_iter()
            .find(|w| w.as_str() == name)
    }
}

// ─── 模型条目（models 列表元素）──────────────────────────────

/// 一个模型的声明：id + 能力。
///
/// 能力整份必填（前五项缺一项就是配置错，serde 会在那项上报缺；tool_updates 可选）——
/// 「没声明」不许冒充成某档默认能力。发现接口拉回来的名单不含能力，
/// 只能当可选名字用，保存前必须在表单里把能力补齐
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelInfo {
    pub id: String,
    /// 能力声明；整块没写时是 None（装配时按模型点名报错）
    #[serde(default)]
    pub capabilities: Option<ModelCapabilities>,
    /// 这个模型默认用哪一档思考；没写 = 跟随端点、全局。写了就必须是它自己声明的
    /// thinking_levels 之一，注册时校验
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<ThinkingLevelConfig>,
}

impl ModelInfo {
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// 模型能力声明（wem.json 里写的形状：前五项必填，tool_updates 不写 = none）
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelCapabilities {
    /// 上下文窗口（token）：压缩阈值与截断按它算
    pub context_window: u32,
    /// 单次最大输出（token）
    pub max_output: u32,
    /// 能接收的输入模态
    pub input: ModelInput,
    /// 支持的思考档：空 = 这个模型不思考。关闭（off）恒可选，不用写进来
    pub thinking_levels: Vec<ThinkingLevelConfig>,
    /// 价格（每百万 token 的计费单位）
    pub cost: ModelCost,
    /// 动态工具更新的投影档位；不写 = none
    #[serde(default, skip_serializing_if = "ToolUpdateConfig::is_none")]
    pub tool_updates: ToolUpdateConfig,
}

/// 模型能接收的输入模态
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ModelInput {
    pub text: bool,
    /// false 的模型投影时图片块降级为文字（防 400）
    pub image: bool,
}

/// 一次调用的价格表（每百万 token）
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ModelCost {
    pub input_per_million: f64,
    pub output_per_million: f64,
}

/// 规范化模型名：剥离上下文标注后缀（[1M]/[200k] 等，展示约定，API 只认纯名；
/// deepseek Responses 端点带标注直接 400）。三协议统一在请求前剥离，
/// 能力查询同样按剥离后形态比对。
pub fn normalize_model(name: &str) -> String {
    match name.find('[') {
        Some(idx) if name.ends_with(']') => name[..idx].to_string(),
        _ => name.to_string(),
    }
}

// ─── EndpointInfo（纯数据，serde 可序列化）─────────────────────

/// Provider 定义。对标 Codex ModelProviderInfo，裁剪 OpenAI 特有字段（requires_openai_auth 等），
/// 裁剪到当前用得到的字段。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EndpointInfo {
    /// provider id（"glm"/"deepseek"/...），config 与切换命令用
    pub id: String,
    /// 显示名
    pub name: String,
    /// API base URL
    pub base_url: String,
    /// 端点说哪种模型接口方言（`chat` / `responses` / `anthropic_messages`）
    pub protocol: ModelApiKind,
    /// 明文 API key（config 里直接写；个人本地用方便，优先级高于 env_key）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_key: Option<String>,
    /// API key 的环境变量名（不直接存 key，学 Codex env_key，敏感信息不进 config）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env_key: Option<String>,
    /// 这个端点的模型默认用哪一档思考；没写 = 跟随全局。模型不支持的档在生效时
    /// 向上夹到最近的可用档，夹过的事实进名册与装配自检
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<ThinkingLevelConfig>,
    /// 思考预算 token（Anthropic 协议 thinking.budget_tokens；deepseek 端点忽略此值）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking_budget: Option<u32>,
    /// 最大输出 token（局域覆盖全局 agent.max_tokens——不同模型输出上限差异大）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// 采样温度（局域覆盖全局 agent.temperature）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f32>,
    /// 额外静态 HTTP headers
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub http_headers: HashMap<String, String>,
    /// header 值来自环境变量（key = header 名，value = 环境变量名）—— 敏感 header 不进 config
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env_http_headers: HashMap<String, String>,
    /// 该端点可用模型（路由表依据；空 = 模型由用户配置/运行时指定）
    #[serde(default)]
    pub models: Vec<ModelInfo>,
    /// 思考回传用空签名形态（对齐 Pi 的 compat.allowEmptySignature）：
    /// false（默认）时，无签名的思考块投影成普通文本块（真 Anthropic 拒收
    /// 无签名 thinking 块）；true 时按 signature:"" 形态保留——适合接受
    /// 空签名的兼容端点
    #[serde(default)]
    pub allow_empty_signature: bool,
}

impl EndpointInfo {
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

    /// headers 合并为 HashMap（静态 http_headers + 解析 env_http_headers）。
    /// 供装配合流进 EndpointConfig.http_headers。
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
}

#[cfg(test)]
mod tests {
    use super::*;

    /// as_str 与 serde 名必须逐字一致（展示层与线上协议用的是同一个名字）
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

    fn info() -> EndpointInfo {
        EndpointInfo::blank("x")
    }

    /// 档位只在文件边界解析：端点与模型的 thinking、能力里的 thinking_levels 都落成
    /// 枚举，非法字符串过不了解析；全局缺省是 medium，端点不写就是跟随
    #[test]
    fn thinking_levels_are_parsed_at_the_file_boundary() {
        let endpoint: EndpointInfo = serde_json::from_value(serde_json::json!({
            "id": "glm",
            "name": "GLM",
            "base_url": "https://open.bigmodel.cn/api/paas/v4",
            "protocol": "chat",
            "thinking": "high",
            "models": [{
                "id": "glm-5.3",
                "thinking": "medium",
                "capabilities": {
                    "context_window": 128000,
                    "max_output": 8192,
                    "input": { "text": true, "image": false },
                    "thinking_levels": ["low", "medium"],
                    "cost": { "input_per_million": 0.0, "output_per_million": 0.0 }
                }
            }]
        }))
        .expect("合法档位");
        assert_eq!(endpoint.thinking, Some(ThinkingLevelConfig::High));
        assert_eq!(
            endpoint.models[0].thinking,
            Some(ThinkingLevelConfig::Medium)
        );
        assert_eq!(
            endpoint.models[0]
                .capabilities
                .as_ref()
                .expect("能力")
                .thinking_levels,
            vec![ThinkingLevelConfig::Low, ThinkingLevelConfig::Medium]
        );
        // 名字表与 serde 名逐字一致：表单按名字认档位，线上按 serde 名收发
        for level in ThinkingLevelConfig::ALL {
            assert_eq!(
                serde_json::to_value(level).unwrap(),
                serde_json::json!(level.as_str()),
                "{level:?}"
            );
            assert_eq!(
                ThinkingLevelConfig::from_str_name(level.as_str()),
                Some(level)
            );
        }
        assert_eq!(ThinkingLevelConfig::from_str_name("max"), None);
        // 配置与名册行的 serde 缺省落到「不思考」
        assert_eq!(ThinkingLevelConfig::default(), ThinkingLevelConfig::Off);
        // 端点没写 = 跟随全局
        assert_eq!(info().thinking, None);

        let config: crate::settings::Config = serde_json::from_str("{}").expect("空配置");
        assert_eq!(config.agent.thinking, ThinkingLevelConfig::Medium);

        // 非法档位：解析当场失败，不落成任意字符串往下传
        let bad_endpoint = serde_json::from_value::<EndpointInfo>(serde_json::json!({
            "id": "glm", "name": "GLM", "base_url": "u", "protocol": "chat",
            "thinking": "max"
        }))
        .expect_err("max 不是档位");
        assert!(bad_endpoint.to_string().contains("max"), "{bad_endpoint}");
        let bad_level = serde_json::from_str::<ModelCapabilities>(
            r#"{"context_window":1,"max_output":1,"input":{"text":true,"image":false},"thinking_levels":["max"],"cost":{"input_per_million":0.0,"output_per_million":0.0}}"#,
        )
        .expect_err("能力里的非法档位");
        assert!(bad_level.to_string().contains("max"), "{bad_level}");
    }

    /// 模型条目的能力必须整块写：缺一项 serde 就在那项上报错，不给默认值
    #[test]
    fn model_info_requires_the_whole_capability_block() {
        let full: ModelInfo = serde_json::from_str(
            r#"{"id":"gpt-4o","capabilities":{"context_window":128000,"max_output":8192,"input":{"text":true,"image":true},"thinking_levels":[],"cost":{"input_per_million":0.0,"output_per_million":0.0}}}"#,
        )
        .unwrap();
        assert_eq!(full.id(), "gpt-4o");
        assert!(full.capabilities.as_ref().expect("能力").input.image);
        assert_eq!(full.thinking, None, "没写默认档 = 跟随");
        // 整块没写：能反序列化但 capabilities 是 None，装配时按模型点名报错
        let bare: ModelInfo = serde_json::from_str(r#"{"id":"glm-4v"}"#).unwrap();
        assert!(bare.capabilities.is_none());
        // 能力块里缺项：反序列化直接失败，报错点名缺的那项
        let missing =
            serde_json::from_str::<ModelInfo>(r#"{"id":"x","capabilities":{"context_window":1}}"#)
                .expect_err("缺能力项必须报错");
        assert!(missing.to_string().contains("missing field"), "{missing}");
    }

    #[test]
    fn vision_models_reads_the_declared_input_modalities() {
        // 声明按 normalize 后形态进集合（[1M] 标注不影响能力判断）
        let mut p = info();
        p.models = vec![
            ModelInfo {
                id: "gpt-4o[1M]".into(),
                capabilities: Some(ModelCapabilities {
                    context_window: 128_000,
                    max_output: 8_192,
                    input: ModelInput {
                        text: true,
                        image: true,
                    },
                    thinking_levels: Vec::new(),
                    cost: ModelCost {
                        input_per_million: 0.0,
                        output_per_million: 0.0,
                    },
                    tool_updates: ToolUpdateConfig::None,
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

    /// tool_updates 不写默认 none；两档名与 serde 一致；未知值（如未实现的
    /// in_history）在文件边界就报错
    #[test]
    fn tool_updates_defaults_to_none_and_names_match_serde() {
        let parse = |extra: &str| {
            serde_json::from_str::<ModelInfo>(&format!(
                r#"{{"id":"m","capabilities":{{"context_window":1,"max_output":1,"input":{{"text":true,"image":false}},"thinking_levels":[],"cost":{{"input_per_million":0.0,"output_per_million":0.0}}{extra}}}}}"#
            ))
        };
        let missing = parse("").unwrap().capabilities.unwrap();
        assert_eq!(missing.tool_updates, ToolUpdateConfig::None);
        let addition = parse(r#","tool_updates":"addition_only""#)
            .unwrap()
            .capabilities
            .unwrap();
        assert_eq!(addition.tool_updates, ToolUpdateConfig::AdditionOnly);
        let bad = parse(r#","tool_updates":"in_history""#).expect_err("未实现的档位应拒绝");
        assert!(bad.to_string().contains("in_history"), "{bad}");

        for value in ToolUpdateConfig::ALL {
            assert_eq!(
                serde_json::to_value(value).unwrap(),
                serde_json::json!(value.as_str())
            );
            assert_eq!(ToolUpdateConfig::from_str_name(value.as_str()), Some(value));
        }
        assert_eq!(ToolUpdateConfig::default(), ToolUpdateConfig::None);
        assert_eq!(ToolUpdateConfig::from_str_name("bogus"), None);
    }
}
