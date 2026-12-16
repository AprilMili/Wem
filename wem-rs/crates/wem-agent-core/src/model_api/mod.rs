//! 只和外面说话的那一层：传输、容错、流句柄、三条 wire。
//!
//! 三条线各归一处：加一种内容块只动 vocabulary；加一条 wire 只加 api/ 一个文件；
//! 改窗口预算只动端点声明（wem-agent 的 agent/endpoints）。词汇与路由都不埋进
//! wire 层——context/ 要读窗口，它不该因此依赖整个 provider。
//!
//! 本模块只收已解析的输入（EndpointConfig），不认识产品配置（wem.json、
//! AgentSettings）；从配置到输入的过程在产品侧装配（agent::endpoints）。

pub mod api;
pub mod config;
pub mod error;
pub mod event;
pub mod factory;
pub mod http;
mod model_api;
pub mod retry;
pub mod stream;
pub mod tool_def;

pub use config::EndpointConfig;
pub use config::{ModelApiKind, normalize_model};
pub use error::{
    ModelApiError, api_error, api_error_with_retry_after, network_error, rate_limit_error,
    response_retry_after,
};
pub use event::{GenerationEvent, GenerationEventStream};
pub use factory::{ModelApiFactory, WireFactory, build_model_api};
pub use model_api::ModelApi;
pub use stream::{AssistantReply, GenerationStream, ToolCall};
pub use tool_def::ToolDef;
