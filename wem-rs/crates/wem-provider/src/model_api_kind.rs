//! 一家服务商用哪种报文格式。
//!
//! 它不属于 `EndpointConfig`：配置里写的是「地址、凭据、模型、生成参数」，
//! 「用哪种报文」是业务选端点时读出来的事实，由调用方单独传给造实例的
//! build_model_api。

use serde::{Deserialize, Serialize};

/// 一家服务商用哪种报文格式。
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
    pub const ALL: [ModelApiKind; 3] = [
        ModelApiKind::Chat,
        ModelApiKind::Responses,
        ModelApiKind::AnthropicMessages,
    ];

    /// 线上的名字（= serde 名）。展示层要这个名字，且必须与序列化一致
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
