use std::sync::Arc;

use crate::model_api::api::{anthropic, chat, responses};
use crate::model_api::{EndpointConfig, ModelApi, ModelApiKind};

/// 造法：一份端点配置 → 一个协议适配器，装配时交进登记表。
/// 生产用 WireFactory 按协议现造，测试给按脚本吐事件的假实现。
pub trait ModelApiFactory: Send + Sync {
    fn build(&self, config: &EndpointConfig) -> Arc<dyn ModelApi> {
        build_model_api(config.clone())
    }
}

pub fn build_model_api(cfg: EndpointConfig) -> Arc<dyn ModelApi> {
    match cfg.wire {
        ModelApiKind::Chat => Arc::new(chat::OpenaiCompletions::new(cfg)),
        ModelApiKind::Responses => Arc::new(responses::OpenaiResponses::new(cfg)),
        ModelApiKind::AnthropicMessages => Arc::new(anthropic::AnthropicMessages::new(cfg)),
    }
}

/// 生产用的造法：按端点配置里的协议现造。路由表缺省用它。
#[derive(Debug, Clone, Copy, Default)]
pub struct WireFactory;

impl ModelApiFactory for WireFactory {}

impl<F> ModelApiFactory for F
where
    F: Fn(&EndpointConfig) -> Arc<dyn ModelApi> + Send + Sync,
{
    fn build(&self, config: &EndpointConfig) -> Arc<dyn ModelApi> {
        self(config)
    }
}
