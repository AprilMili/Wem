//! 三家报文的实现：一种报文一个文件，只做「内部消息 → 线格式」的翻译与事件解析。
//!
//! 三家的形状各有各的前提，所以不设共同父类：它们都实现 wem-agent-core 的
//! ModelApi，共用的只有传输（http）与图片物化（image）。

pub mod anthropic;
pub mod chat;
pub(crate) mod image;
pub mod responses;
pub(crate) mod tool_schema;
