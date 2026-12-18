//! Audio 的 RPC 形状 — audio.status / audio.config.*
//!
//! wem.json 的 audio 段（provider 列表、选谁干活）是配置形状，在 crate::settings；
//! 这里只有出线的部分：应答，以及 daemon 翻译成错误码的域错误。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::settings::AudioBackend;

// ─── RPC（audio.* 命名空间）────────────────────────────────────

/// audio.status RPC 的应答体
#[derive(Debug, Serialize)]
pub struct AudioStatus {
    /// 当前生效后端（None = 无配置且本地模型不在位）
    pub active: Option<ActiveBackendView>,
    /// 本地模型文件是否就绪（只查文件不加载）
    #[serde(rename = "local_ready")]
    pub is_local_ready: bool,
    /// 本地模型目录名
    pub local_model: String,
}

#[derive(Debug, Serialize)]
pub struct ActiveBackendView {
    pub id: String,
    pub wire: AudioBackend,
}

/// audio.config.read 的返回：wem.json 的 [audio] 段原文（api_key 已打码）。
/// 段里的形状由配置文件决定，只有外层这一个键进类型（同 AgentSection）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AudioSectionView {
    pub audio: Value,
}

/// audio.config.write 的返回：写完之后生效的后端数与当前默认后端
///（active = 那个后端的 id；没有可用后端时为 null）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioConfigSummary {
    pub ok: bool,
    pub provider_count: usize,
    pub active: Option<String>,
}

/// audio 域错误（daemon 映射到 RPC 错误码；客户端按类别提示）
#[derive(Debug)]
pub enum AudioError {
    /// 无任何可用后端（无配置且本地模型不在位）
    NotConfigured,
    /// 输入音频为空
    EmptyAudio,
    /// provider 缺少 API key（api_key/env_key 都没给）
    MissingKey { provider: String },
    /// 单次音频超上限（长录音客户端分段）
    AudioTooLarge { size_mb: usize, limit_mb: usize },
    /// 下游失败（HTTP 服务 / 本地推理），带原始信息
    Provider(String),
}
