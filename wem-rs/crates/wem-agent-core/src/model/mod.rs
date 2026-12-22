//! 模型接入：一个模型叫什么、能做什么、怎么跟它说话。
//!
//! 这一块不依赖 `agent/` 里的任何东西，只依赖外部库（HTTP、serde 这些）。
//! 边界靠目录守：想让 agent 的东西进来，就得先做到这一层来改 `use`。
//!
//! 四条线各归一处：加一种内容块只动 `vocabulary`；加一家报文 只加 `api/`
//! 一个文件；改端点声明与选择只动业务（wem-agent 的 `agent/catalog`）；
//! 改契约只动 model_api.rs。

pub mod endpoint_config;
pub mod event;
pub mod factory;
pub mod http;
pub mod model;
pub mod model_api;
pub mod model_api_kind;
pub mod model_capabilities;
pub mod model_error;
pub mod retry;
pub mod stream;
pub mod tool_def;
pub mod vocabulary;

pub use endpoint_config::{EndpointConfig, ThinkingLevel, normalize_model};
pub use event::{GenerationEvent, GenerationEventStream};
pub use factory::{ModelApiFactory, build_model_api};
pub use model::Model;
pub use model_api::ModelApi;
pub use model_api_kind::ModelApiKind;
pub use model_capabilities::{ModelCapabilities, ModelCost, ModelInput};
pub use model_error::{
    ModelApiError, api_error, api_error_with_retry_after, network_error, rate_limit_error,
    response_retry_after,
};
pub use stream::{AssistantReply, GenerationStream, ToolCall};
pub use tool_def::ToolDef;
