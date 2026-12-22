//! ModelSettings — [agent] 段里模型目录要的那部分：端点、路由、压缩模型、
//! 生成参数的全局默认。产品设置（额度、钩子、harness 预设）在 sessions::settings。
//!
//! 配置文件的形状在 wem-protocol 的 settings，daemon 读文件后翻成这一份；
//! 之后目录只认自己这套词（端点在目录眼里就是 declaration 的 EndpointInfo）。

use std::collections::HashMap;

use wem_agent_core::model::ThinkingLevel;

use crate::agent::catalog::EndpointInfo;

/// 一条具名路由：包住哪些端点、按什么顺序试（数组顺序就是试的顺序）
#[derive(Debug, Clone, Default)]
pub struct RouteConfig {
    pub endpoints: Vec<String>,
}

/// 压缩这一路的配置：`model` 与 `[agent].model` 同一种写法（`<端点或路由>/<模型>`，
/// 或全目录唯一的裸模型名），缺省 = 沿用会话模型
#[derive(Debug, Clone, Default)]
pub struct CompactionConfig {
    pub model: Option<String>,
}

/// 模型目录的设置。两级配置模型：全局（本 struct）给默认值，局域（endpoints 的
/// EndpointInfo）同名字段优先覆盖，合并点在 catalog 的 build_catalog
#[derive(Debug, Clone)]
pub struct ModelSettings {
    /// 默认用哪个模型：`<端点或路由>/<模型>`，或全目录唯一声明它的裸模型名
    pub model: String,
    /// 具名路由：`[routes.auto] = { endpoints = ["…"] }`
    pub routes: std::collections::BTreeMap<String, RouteConfig>,
    /// 压缩这一路用哪一路（缺省 = 会话模型）
    pub compaction: CompactionConfig,
    /// 最大输出 token（全局默认；端点可用 max_tokens 覆盖）
    pub max_tokens: u32,
    /// 采样温度的全局默认：端点写死的、会话创建时显式给的都比它优先
    pub temperature: f32,
    /// 思考档位的全局默认（[agent].thinking）：会话、模型、端点都没指定时用它
    pub thinking: ThinkingLevel,
    /// 思考预算的全局默认（Anthropic 协议用；端点同名覆盖）
    pub thinking_budget: Option<u32>,
    /// 全局 HTTP headers（端点的 http_headers 同名字段优先）
    pub custom_headers: HashMap<String, String>,
    /// 多端点配置（[agent].endpoints；空 = 装配报错）
    pub endpoints: Vec<EndpointInfo>,
    /// 非 vision 模型收到图片时的文字占位。它是模型可见的话，由调用方从文案组件取
    ///（daemon 从默认文案，独立使用者从自己那套）；None = 不给占位
    pub no_vision_text: Option<String>,
}

impl Default for ModelSettings {
    fn default() -> Self {
        Self {
            model: String::new(),
            routes: std::collections::BTreeMap::new(),
            compaction: CompactionConfig::default(),
            max_tokens: 16_384,
            temperature: 0.3,
            thinking: ThinkingLevel::Medium,
            thinking_budget: None,
            custom_headers: HashMap::new(),
            endpoints: Vec::new(),
            no_vision_text: None,
        }
    }
}
