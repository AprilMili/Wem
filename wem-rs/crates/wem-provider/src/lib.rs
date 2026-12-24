//! Wem Provider — 模型服务商的实现
//!
//! 跟外面说话的那一层：三家报文（Chat Completions / Responses / Anthropic Messages）
//! 的请求投影与事件解析、进程级共享的 HTTP 客户端、SSE 拆帧、超时与状态码映射，
//! 以及按报文种类造实例的工厂。
//!
//! 依赖只有一个方向：本 crate → wem-agent-core。模型要会什么的契约（ModelApi）与
//! 三家共用的词汇在内核，实现在这里；内核不认识本 crate。

#![warn(unreachable_pub)]

pub mod endpoint_config;
pub mod factory;
pub mod http;
pub mod image_probe;
pub mod model_api;
pub mod model_api_kind;

#[cfg(test)]
mod tests;

pub use endpoint_config::{EndpointConfig, normalize_model};
pub use factory::{ModelApiFactory, build_model_api};
pub use model_api_kind::ModelApiKind;
