//! 语音识别域：status 是统一入口（按配置选后端、查本地模型就绪），后端分
//! 本地（SenseVoice 模型文件在位即用）与 OpenAI 兼容的 HTTP 端点两种。

pub mod config;
pub mod dispatch;
pub mod local;
pub mod transcriber_choice;

pub use config::{AudioBackend, AudioConfig, AudioProvider};
pub use dispatch::{ActiveBackend, AudioStatus, status};
