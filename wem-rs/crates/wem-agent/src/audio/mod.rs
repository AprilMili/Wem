//! 语音识别域：transcribe / status 是统一入口（选后端、校验、分发），后端分
//! 本地（sherpa-onnx SenseVoice + VAD）与 OpenAI 兼容的 HTTP 端点两种。

pub mod config;
pub mod dispatch;
pub mod local;
pub mod openai;
pub mod selection;

pub use config::{AudioBackend, AudioConfig, AudioProvider};
pub use dispatch::{ActiveBackend, AudioError, AudioStatus, TranscribeSegment, status, transcribe};
