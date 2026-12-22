//! Audio 的 RPC 形状 — audio.status / audio.config.*
//!
//! wem.json 的 audio 段（provider 列表、选谁干活）是配置形状，在 crate::settings；
//! 这里只有出线的应答。错误走 RPC 错误码那一层，没有域错误枚举出线。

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
