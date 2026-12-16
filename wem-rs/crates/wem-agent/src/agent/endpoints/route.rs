//! 供应商选择：这一轮交出去的那个 provider 对象长什么样。
//!
//! 内核只认识 `Provider` 这一个契约，不知道「自动还是指定」——选择发生在这里，交
//! 过去的都是同一个 trait 的实现：`auto` 把配置注册的几家包成一个对象（调用时按策略
//! 挑一家、失败换下一家），指定某家就只有那一家。切换（改配置热重载）只是让登记表
//! 下一轮交回另一个对象，内核一行不动。

use std::sync::{Arc, Mutex};

use async_trait::async_trait;

use wem_agent_core::model_api::{GenerationStream, ModelApi, ModelApiError, ToolDef};
use wem_agent_core::vocabulary::ProtocolMessage;

/// 配置里写这个名字 = 让业务在各家之间自动选（一家失败换下一家）
pub const AUTO_PROVIDER: &str = "auto";

/// 一家失败之后换哪一家：判据是业务的（健康度、成本、额度），这里只留可注入的缝
pub trait RoutePolicy: Send + Sync {
    /// 候选只有 `count` 家时，这一轮按什么顺序试（返回候选下标；没列的不试）
    fn order(&self, count: usize) -> Vec<usize>;
}

/// 默认策略：按配置里注册的顺序试——先写的那家先用，失败换下一家
#[derive(Debug, Default, Clone, Copy)]
pub struct InOrder;

impl RoutePolicy for InOrder {
    fn order(&self, count: usize) -> Vec<usize> {
        (0..count).collect()
    }
}

/// 凭据从哪来：配置里直接写的明文，还是某个环境变量的名字。
/// 配置里本来就是二选一，照实写——空串表示「这一家不要鉴权」（ollama / vLLM）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credential {
    Inline(String),
    Env(String),
}

/// 一个具体入口：地址 + 凭据 + 用哪种协议。
///
/// 它同时是交给内核的那个协议对象：把端点 id 挂在适配器外面，「现在实际用的是哪一家」
/// 只能由它自己说——从配置反推的话，切过去之后界面还显示旧的
#[derive(Clone)]
pub struct Endpoint {
    pub id: String,
    pub base_url: String,
    pub api: Arc<dyn ModelApi>,
    pub credential: Credential,
}

#[async_trait]
impl ModelApi for Endpoint {
    async fn stream_generation(
        &self,
        system: &str,
        messages: &[ProtocolMessage],
        tools: &[ToolDef],
    ) -> Result<GenerationStream, ModelApiError> {
        self.api.stream_generation(system, messages, tools).await
    }

    async fn complete_generation(
        &self,
        system: &str,
        messages: &[ProtocolMessage],
        tools: &[ToolDef],
    ) -> Result<String, ModelApiError> {
        self.api.complete_generation(system, messages, tools).await
    }

    fn name(&self) -> Option<String> {
        Some(self.id.clone())
    }
}

/// `auto`：一次调用里在几家之间挑一家，失败了换下一家。
///
/// 候选就是配置注册的那几家（各带自己的端点配置，模型名用本轮请求的那个）；
/// 「怎么挑」由 [`RoutePolicy`] 定。自报家门报的是最近一次真正服务的那一家——
/// 还没发过请求时报 `auto` 本身。
pub struct AutoRouteProvider {
    routes: Vec<(String, Arc<dyn ModelApi>)>,
    policy: Arc<dyn RoutePolicy>,
    /// 最近一次真正服务的那一家（名字）
    served: Mutex<Option<String>>,
}

impl AutoRouteProvider {
    pub fn new(routes: Vec<(String, Arc<dyn ModelApi>)>, policy: Arc<dyn RoutePolicy>) -> Self {
        Self {
            routes,
            policy,
            served: Mutex::new(None),
        }
    }

    fn mark_served(&self, id: &str) {
        *self
            .served
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = Some(id.to_string());
    }

    /// 全部尝试都失败（或一家都没有）时交回去的错误：最后一次尝试的那份最接近事实，
    /// 一份都没有时给一条明确的错而不是 panic
    fn exhausted(failure: Option<ModelApiError>) -> ModelApiError {
        failure.unwrap_or_else(|| ModelApiError::Api {
            status: 0,
            message: "auto：没有可用的供应商（配置里一家都没注册）".to_string(),
            retry_after_ms: None,
        })
    }
}

#[async_trait]
impl ModelApi for AutoRouteProvider {
    async fn stream_generation(
        &self,
        system: &str,
        messages: &[ProtocolMessage],
        tools: &[ToolDef],
    ) -> Result<GenerationStream, ModelApiError> {
        let mut failure: Option<ModelApiError> = None;
        // 开流是异步的：逐家 await，失败了再试下一家
        for index in self.policy.order(self.routes.len()) {
            let Some((id, provider)) = self.routes.get(index) else {
                continue;
            };
            match provider.stream_generation(system, messages, tools).await {
                Ok(stream) => {
                    self.mark_served(id);
                    return Ok(stream);
                }
                Err(error) => {
                    tracing::warn!(provider = %id, %error, "auto：这一家失败，换下一家");
                    failure = Some(error);
                }
            }
        }
        Err(Self::exhausted(failure))
    }

    async fn complete_generation(
        &self,
        system: &str,
        messages: &[ProtocolMessage],
        tools: &[ToolDef],
    ) -> Result<String, ModelApiError> {
        let mut failure: Option<ModelApiError> = None;
        for index in self.policy.order(self.routes.len()) {
            let Some((id, provider)) = self.routes.get(index) else {
                continue;
            };
            match provider.complete_generation(system, messages, tools).await {
                Ok(text) => {
                    self.mark_served(id);
                    return Ok(text);
                }
                Err(error) => {
                    tracing::warn!(provider = %id, %error, "auto：这一家失败，换下一家");
                    failure = Some(error);
                }
            }
        }
        Err(Self::exhausted(failure))
    }

    fn name(&self) -> Option<String> {
        self.served
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
            .or_else(|| Some(AUTO_PROVIDER.to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wem_agent_core::model_api::GenerationEvent;

    /// 假的一家：要么直接失败，要么回一段固定的话
    struct Stub {
        reply: Result<&'static str, &'static str>,
    }

    #[async_trait]
    impl ModelApi for Stub {
        async fn stream_generation(
            &self,
            _system: &str,
            _messages: &[ProtocolMessage],
            _tools: &[ToolDef],
        ) -> Result<GenerationStream, ModelApiError> {
            match self.reply {
                Ok(text) => Ok(GenerationStream::new(Box::pin(futures::stream::iter(
                    vec![Ok(GenerationEvent::TextDelta {
                        text: text.to_string(),
                    })],
                )))),
                Err(reason) => Err(ModelApiError::Network(reason.to_string())),
            }
        }

        async fn complete_generation(
            &self,
            _system: &str,
            _messages: &[ProtocolMessage],
            _tools: &[ToolDef],
        ) -> Result<String, ModelApiError> {
            self.reply
                .map(str::to_string)
                .map_err(|reason| ModelApiError::Network(reason.to_string()))
        }
    }

    fn stub(id: &str, reply: Result<&'static str, &'static str>) -> (String, Arc<dyn ModelApi>) {
        (id.to_string(), Arc::new(Stub { reply }))
    }

    /// auto：第一家失败就换下一家，成功的那家被记成「实际服务的」
    #[tokio::test]
    async fn auto_switches_to_the_next_provider_when_one_fails() {
        let auto = AutoRouteProvider::new(
            vec![
                stub("broken", Err("connection refused")),
                stub("healthy", Ok("hello")),
            ],
            Arc::new(InOrder),
        );
        assert_eq!(
            auto.name().as_deref(),
            Some("auto"),
            "还没发过请求时报 auto"
        );
        assert_eq!(
            auto.complete_generation("s", &[], &[]).await.unwrap(),
            "hello"
        );
        assert_eq!(
            auto.name().as_deref(),
            Some("healthy"),
            "自报家门要报真正服务的那一家"
        );

        // 开流走同一条换家逻辑
        auto.stream_generation("s", &[], &[]).await.unwrap();
        assert_eq!(auto.name().as_deref(), Some("healthy"));
    }

    /// 全都失败：把错误交回去，不静默成功
    #[tokio::test]
    async fn auto_reports_failure_when_every_provider_fails() {
        let auto = AutoRouteProvider::new(
            vec![stub("a", Err("first down")), stub("b", Err("second down"))],
            Arc::new(InOrder),
        );
        let error = auto
            .complete_generation("s", &[], &[])
            .await
            .expect_err("两家都失败就该报错");
        assert!(
            error.to_string().contains("second down"),
            "报的是最后一次尝试的错误: {error}"
        );
    }

    /// 指定某家时只有那一家：它失败了就失败，不换下一家
    #[tokio::test]
    async fn a_pinned_provider_does_not_switch_to_another() {
        let pinned = Endpoint {
            id: "openai".to_string(),
            base_url: "https://api.openai.com".to_string(),
            credential: Credential::Env("OPENAI_API_KEY".to_string()),
            api: Arc::new(Stub {
                reply: Err("openai down"),
            }),
        };
        assert_eq!(pinned.name().as_deref(), Some("openai"));
        let error = pinned
            .complete_generation("s", &[], &[])
            .await
            .expect_err("指定的一家失败就是失败");
        assert!(error.to_string().contains("openai down"), "{error}");
    }
}
