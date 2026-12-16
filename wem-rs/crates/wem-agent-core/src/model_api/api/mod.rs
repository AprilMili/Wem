//! 三条 wire：每条只做「消息到线格式的翻译」，传输与重试在 http 与 retry。

pub mod anthropic;
pub mod chat;
pub(crate) mod image;
pub mod responses;
