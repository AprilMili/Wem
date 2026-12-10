use std::sync::Arc;

use crate::provider::api::{anthropic, chat, responses};
use crate::provider::{Provider, ProviderConfig, WireApi};

/// 造法：一份端点配置 → 一个模型实现，装配时交进登记表。
/// 生产用 WireFactory 按协议现造，测试给按脚本吐事件的假实现。
pub trait ProviderFactory: Send + Sync {
    fn build(&self, config: &ProviderConfig) -> Arc<dyn Provider> {
        build_provider(config.clone())
    }
}

pub fn build_provider(cfg: ProviderConfig) -> Arc<dyn Provider> {
    match cfg.wire {
        WireApi::Chat => Arc::new(chat::ChatClient::new(cfg)),
        WireApi::Responses => Arc::new(responses::ResponsesClient::new(cfg)),
        WireApi::AnthropicMessages => Arc::new(anthropic::AnthropicClient::new(cfg)),
    }
}

/// 生产用的造法：按端点配置里的协议现造。路由表缺省用它。
#[derive(Debug, Clone, Copy, Default)]
pub struct WireFactory;

impl ProviderFactory for WireFactory {}

impl<F> ProviderFactory for F
where
    F: Fn(&ProviderConfig) -> Arc<dyn Provider> + Send + Sync,
{
    fn build(&self, config: &ProviderConfig) -> Arc<dyn Provider> {
        self(config)
    }
}
