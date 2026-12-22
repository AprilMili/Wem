//! 供应商选择：这一轮交出去的那个 provider 对象长什么样。
//!
//! 内核只认识 `Provider` 这一个契约，不知道「自动还是指定」——选择发生在这里，交
//! 过去的都是同一个 trait 的实现：`auto` 把配置注册的几家包成一个对象（调用时按策略
//! 挑一家、失败换下一家），指定某家就只有那一家。切换（改配置热重载）只是让登记表
//! 下一轮交回另一个对象，内核一行不动。

use std::sync::Arc;

use async_trait::async_trait;

use wem_agent_core::model::vocabulary::ModelMessage;
use wem_agent_core::model::{GenerationStream, ModelApi, ModelApiError, ToolDef};

/// 凭据从哪来：配置里直接写的明文，还是某个环境变量的名字。
/// 配置里本来就是二选一，照实写——空串表示「这一家不要鉴权」（ollama / vLLM）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Credential {
    Inline(String),
    Env(String),
}

impl Credential {
    /// 这一份凭据现在拿不拿得到：自检在注册后问一次，别等第一次请求被拒。
    ///
    /// 明文非空可用，明文空串是「这一家不要鉴权」也算可用；`Env` 指向的环境变量在
    /// 当前进程里读不到或为空就是错，点名变量与后果
    pub fn available(&self) -> Result<(), String> {
        match self {
            Credential::Inline(_) => Ok(()),
            Credential::Env(name) => match std::env::var(name) {
                Ok(value) if !value.trim().is_empty() => Ok(()),
                _ => Err(format!(
                    "环境变量 {name} 没设置或为空：这一家的凭据取不到，第一次请求会被拒（设置 {name}，或在端点里直接写 api_key）"
                )),
            },
        }
    }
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
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<GenerationStream, ModelApiError> {
        Ok(self
            .api
            .stream_generation(system, messages, tools)
            .await?
            .with_endpoint(self.id.clone()))
    }

    async fn complete_generation(
        &self,
        system: &str,
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<String, ModelApiError> {
        self.api.complete_generation(system, messages, tools).await
    }
}

/// `auto`：一次调用里在几家之间挑一家，失败了换下一家。
///
/// 候选 = 路由列出的端点里声明了这个模型的那几家（各带自己的端点配置与它自己声明的
/// 模型名），按路由列的顺序试——先写的那家先用。自报家门报的是最近一次真正服务的
/// 那一家——还没发过请求时报路由名本身。
pub struct AutoRouteProvider {
    routes: Vec<(String, Arc<dyn ModelApi>)>,
}

impl AutoRouteProvider {
    pub fn new(routes: Vec<(String, Arc<dyn ModelApi>)>) -> Self {
        Self { routes }
    }

    /// 全部尝试都失败（或一家都没有）时交回去的错误：最后一次尝试的那份最接近事实，
    /// 一份都没有时给一条明确的错而不是 panic
    fn exhausted(failure: Option<ModelApiError>) -> ModelApiError {
        failure.unwrap_or_else(|| ModelApiError::Api {
            status: 0,
            message: "auto：没有可用的候选端点（路由里没有声明这个模型的端点）".to_string(),
            retry_after_ms: None,
        })
    }
}

#[async_trait]
impl ModelApi for AutoRouteProvider {
    async fn stream_generation(
        &self,
        system: &str,
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<GenerationStream, ModelApiError> {
        let mut failure: Option<ModelApiError> = None;
        // 开流是异步的：逐家 await，失败了再试下一家
        for (id, provider) in &self.routes {
            match provider.stream_generation(system, messages, tools).await {
                Ok(stream) => {
                    return Ok(stream.with_endpoint(id.clone()));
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
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<String, ModelApiError> {
        let mut failure: Option<ModelApiError> = None;
        for (id, provider) in &self.routes {
            match provider.complete_generation(system, messages, tools).await {
                Ok(text) => {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use wem_agent_core::model::GenerationEvent;

    /// 假的一家：要么直接失败，要么回一段固定的话
    struct Stub {
        reply: Result<&'static str, &'static str>,
    }

    #[async_trait]
    impl ModelApi for Stub {
        async fn stream_generation(
            &self,
            _system: &str,
            _messages: &[ModelMessage],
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
            _messages: &[ModelMessage],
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
        let auto = AutoRouteProvider::new(vec![
            stub("broken", Err("connection refused")),
            stub("healthy", Ok("hello")),
        ]);
        assert_eq!(
            auto.complete_generation("s", &[], &[]).await.unwrap(),
            "hello"
        );

        // 开流走同一条换家逻辑
        auto.stream_generation("s", &[], &[]).await.unwrap();
    }

    /// 全都失败：把错误交回去，不静默成功
    #[tokio::test]
    async fn auto_reports_failure_when_every_provider_fails() {
        let auto = AutoRouteProvider::new(vec![
            stub("a", Err("first down")),
            stub("b", Err("second down")),
        ]);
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
        let error = pinned
            .complete_generation("s", &[], &[])
            .await
            .expect_err("指定的一家失败就是失败");
        assert!(error.to_string().contains("openai down"), "{error}");
    }

    /// 凭据自检：明文（含空串 = 不要鉴权）可用；`Env` 变量没设置点名环境变量与后果
    #[test]
    fn credential_availability_names_a_missing_env_var() {
        assert_eq!(Credential::Inline("sk-x".to_string()).available(), Ok(()));
        assert_eq!(
            Credential::Inline(String::new()).available(),
            Ok(()),
            "空串是「这一家不要鉴权」，不是缺凭据"
        );

        let missing = "WEM_TEST_MISSING_CREDENTIAL_KEY";
        let error = Credential::Env(missing.to_string())
            .available()
            .expect_err("没设置的环境变量要报错");
        assert!(error.contains(missing), "{error}");
        assert!(error.contains("第一次请求会被拒"), "{error}");
    }
}
