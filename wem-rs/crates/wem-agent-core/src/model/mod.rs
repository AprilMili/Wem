//! 模型这一层：一个模型叫什么、能做什么、跟它说话要满足什么约定。
//!
//! 这里只有约定与模型事实：接口契约（ModelApi）、一次生成的事件流与聚合、三家
//! 共用的词汇、能力声明与重试策略。跟外面说话的实现（三家报文、HTTP 客户端、SSE
//! 拆帧、端点配置与造实例的工厂）在 wem-provider，方向是它依赖本 crate，反过来不行
//! （tests/dependencies.rs 钉着）。
//!
//! 这一块不依赖 agent/ 里的任何东西，只依赖外部库（serde 这些）。边界靠目录守：
//! 想让 agent 的东西进来，就得先做到这一层来改 use。
//!
//! 四条线各归一处：加一种内容块只动 vocabulary；加一家报文只加 wem-provider 的
//! model_api/ 一个文件；改端点声明与选择只动业务（wem-agent 的 agent/catalog）；
//! 改契约只动 model_api.rs。

pub mod event;
pub mod model;
pub mod model_api;
pub mod model_capabilities;
pub mod model_error;
pub mod retry;
pub mod stream;
pub mod tool_def;
pub mod vocabulary;

pub use event::{GenerationEvent, GenerationEventStream};
pub use model::Model;
pub use model_api::ModelApi;
pub use model_capabilities::{
    ModelCapabilities, ModelCost, ModelInput, ThinkingLevel, ToolUpdateSupport,
};
pub use model_error::{
    ModelApiError, api_error, api_error_with_retry_after, network_error, rate_limit_error,
};
pub use stream::{AssistantReply, GenerationStream, ToolCall};
pub use tool_def::ToolDef;
