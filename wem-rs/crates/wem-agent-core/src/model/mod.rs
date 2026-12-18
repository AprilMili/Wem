//! 模型接入：一个模型叫什么、能做什么、怎么跟它说话。
//!
//! 这一块不依赖 `agent/` 里的任何东西，只依赖外部库（HTTP、serde 这些）。
//! 边界靠目录守：想让 agent 的东西进来，就得先做到这一层来改 `use`。
//!
//! 四条线各归一处：加一种内容块只动 `vocabulary`；加一家报文 只加 `api/`
//! 一个文件；改端点声明与选择只动业务（wem-agent 的 `agent/endpoints`）；
//! 改契约只动 `api.rs`。

pub mod api;
pub mod capabilities;
pub mod config;
pub mod error;
pub mod event;
pub mod factory;
pub mod http;
pub mod kind;
pub mod model;
pub mod retry;
pub mod stream;
pub mod tool_def;
pub mod vocabulary;

pub use api::ModelApi;
pub use capabilities::{ModelCapabilities, ModelCost, ModelInput};
pub use config::EndpointConfig;
pub use config::normalize_model;
pub use error::{
    ModelApiError, api_error, api_error_with_retry_after, network_error, rate_limit_error,
    response_retry_after,
};
pub use event::{GenerationEvent, GenerationEventStream};
pub use factory::{ModelApiFactory, build_model_api};
pub use kind::ModelApiKind;
pub use model::Model;
pub use stream::{AssistantReply, GenerationStream, ToolCall};
pub use tool_def::ToolDef;
