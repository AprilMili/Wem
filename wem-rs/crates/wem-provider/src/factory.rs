use std::sync::Arc;

use wem_agent_core::model::ModelApi;

use crate::model_api::{anthropic, chat, responses};
use crate::{EndpointConfig, ModelApiKind};

/// 造法：用哪种报文（协议）+ 一份端点配置 → 一个协议适配器，装配时交进登记表。
///
/// 报文种类由调用方给，不放在配置里：配置只管「打给谁、怎么打」，
/// 「用哪种方言」是业务选端点时读出来的事实，不该跟着配置一路往下传
pub trait ModelApiFactory: Send + Sync {
    fn build(&self, kind: ModelApiKind, config: &EndpointConfig) -> Arc<dyn ModelApi> {
        build_model_api(kind, config.clone())
    }
}

pub fn build_model_api(kind: ModelApiKind, cfg: EndpointConfig) -> Arc<dyn ModelApi> {
    match kind {
        ModelApiKind::Chat => Arc::new(chat::OpenaiCompletions::new(cfg)),
        ModelApiKind::Responses => Arc::new(responses::OpenaiResponses::new(cfg)),
        ModelApiKind::AnthropicMessages => Arc::new(anthropic::AnthropicMessages::new(cfg)),
    }
}

impl<F> ModelApiFactory for F
where
    F: Fn(ModelApiKind, &EndpointConfig) -> Arc<dyn ModelApi> + Send + Sync,
{
    fn build(&self, kind: ModelApiKind, config: &EndpointConfig) -> Arc<dyn ModelApi> {
        self(kind, config)
    }
}
