//! EndpointConfig：一份模型服务的完整构造参数（地址、凭据、模型、生成参数），每个 Turn 开始时解析一次。

/// 规范化模型名：剥离上下文标注后缀（[1M]/[200k] 等，展示约定，API 只认纯名；
/// deepseek Responses 端点带标注直接 400）。三协议统一在请求前剥离，
/// 能力查询同样按剥离后形态比对。
pub fn normalize_model(name: &str) -> String {
    match name.find('[') {
        Some(idx) if name.ends_with(']') => name[..idx].to_string(),
        _ => name.to_string(),
    }
}

#[derive(Debug, Clone)]
pub struct EndpointConfig {
    /// API key（空 = ollama/vLLM 这类本地服务商无鉴权）
    pub api_key: String,
    pub base_url: String,
    pub model: String,
    /// 最大输出 token（两级配置合流后的值）
    pub max_tokens: u32,
    /// 额外 HTTP headers（env 解析后；含 Authorization = 用户接管鉴权）
    pub http_headers: std::collections::HashMap<String, String>,
    /// 端点写死的采样温度。三层取第一个有值的：端点写死的、会话创建时显式给的
    ///（Turn 开始时经 for_turn 带入）、全局默认 default_temperature
    pub temperature: Option<f32>,
    /// 全局默认的采样温度（[agent].temperature）：端点与 会话都没给时用它
    pub default_temperature: Option<f32>,
    /// 思考强度（Chat → reasoning_effort；Responses → reasoning.effort；
    /// Anthropic → output_config.effort）
    pub reasoning_effort: Option<String>,
    /// 思考模式开关（Chat → thinking.type；Anthropic → 发/不发 thinking；
    /// Responses 无开关）
    pub thinking_enabled: Option<bool>,
    /// 思考预算（Anthropic → thinking.budget_tokens；其他协议忽略）
    pub thinking_budget: Option<u32>,
    /// vision 模型 id 集合（normalize 后；不在集合内的模型投影时图片降级文字）
    pub vision_models: std::collections::HashSet<String>,
    /// 思考回传用空签名形态（对齐 Pi 的 compat.allowEmptySignature）：
    /// false（默认）时无签名思考块投影成普通文本；true 时按 signature:"" 保留
    pub allow_empty_signature: bool,
    /// 非 vision 模型的图片降级文案：业务装配时从 PromptText 取（模型可见的话
    /// 不由内核定）。None 只在不需要图片投影的测试配置里出现
    pub no_vision_text: Option<String>,
    /// 前缀缓存的路由 key（Chat 与 Responses 的 prompt_cache_key）。
    /// 会话一级的值：同一个会话的前缀才可能命中，由装配时按 agent 填入；
    /// 不写死在端点模板上，免得跨会话抢同一条缓存队列
    pub prompt_cache_key: Option<String>,
}

impl Default for EndpointConfig {
    fn default() -> Self {
        Self {
            api_key: String::new(),
            base_url: String::new(),
            model: String::new(),
            max_tokens: 16_384,
            http_headers: Default::default(),
            temperature: None,
            default_temperature: None,
            reasoning_effort: None,
            thinking_enabled: None,
            thinking_budget: None,
            vision_models: Default::default(),
            allow_empty_signature: false,
            no_vision_text: None,
            prompt_cache_key: None,
        }
    }
}

impl EndpointConfig {
    /// 前缀缓存路由 key：装配时按 agent 填入（同一会话的前缀才可能命中）
    pub fn with_prompt_cache_key(mut self, key: Option<&str>) -> Self {
        self.prompt_cache_key = key.map(str::to_string);
        self
    }

    /// 每轮开始：写入本轮模型名；温度按「端点写死 → 会话显式给 → 全局默认」取第一个
    /// 有值的；会话未设置 thinking 时沿用端点默认
    pub fn for_turn(
        mut self,
        model: String,
        temperature: Option<f32>,
        thinking: Option<&str>,
    ) -> Self {
        self.model = model;
        self.temperature = self
            .temperature
            .or(temperature)
            .or(self.default_temperature);
        match thinking {
            Some("off") => {
                self.thinking_enabled = Some(false);
                self.reasoning_effort = None;
            }
            Some(level @ ("low" | "medium" | "high")) => {
                self.thinking_enabled = Some(true);
                self.reasoning_effort = Some(level.to_string());
            }
            _ => {}
        }
        self
    }

    /// 图片降级文案。expect 的理由：真正会投影图片的装配（agent::catalog）
    /// 必填这一段；缺了就是装配漏了业务文案，宁可当场失败也不发一句空话给模型
    pub(crate) fn no_vision(&self) -> &str {
        self.no_vision_text
            .as_deref()
            .expect("图片降级文案必须由业务装配提供（EndpointConfig.no_vision_text）")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn turn_settings_are_baked_into_endpoint_config() {
        let config = EndpointConfig {
            reasoning_effort: Some("max".into()),
            thinking_enabled: Some(true),
            thinking_budget: Some(4096),
            ..EndpointConfig::default()
        };

        let off = config
            .clone()
            .for_turn("glm-5".into(), Some(0.7), Some("off"));
        assert_eq!(off.model, "glm-5");
        assert_eq!(off.temperature, Some(0.7));
        assert_eq!(off.thinking_enabled, Some(false));
        assert_eq!(off.reasoning_effort, None);
        assert_eq!(off.thinking_budget, Some(4096));

        let high = config.for_turn("glm-5".into(), Some(0.2), Some("high"));
        assert_eq!(high.thinking_enabled, Some(true));
        assert_eq!(high.reasoning_effort.as_deref(), Some("high"));

        let endpoint_fixed = EndpointConfig {
            temperature: Some(0.4),
            ..EndpointConfig::default()
        }
        .for_turn("glm-5".into(), Some(0.8), None);
        assert_eq!(endpoint_fixed.temperature, Some(0.4));

        // 会话没显式给：用全局默认；全局也没有：不设（API 默认值）
        let global = EndpointConfig {
            default_temperature: Some(0.5),
            ..EndpointConfig::default()
        }
        .for_turn("glm-5".into(), None, None);
        assert_eq!(global.temperature, Some(0.5));
        let unset = EndpointConfig::default().for_turn("glm-5".into(), None, None);
        assert_eq!(unset.temperature, None);
    }
}
