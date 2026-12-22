//! audio 的统一入口 — 按配置选后端
//!
//! 选型在 transcriber_choice.rs，本地模型的就绪查询在 local.rs。

use std::path::Path;

use super::audio_config::{AudioBackend, AudioConfig};

use super::local;
use super::transcriber_choice;

// ─── 出线的形状 ────────────────────────────────────────────────

/// audio.status 的结果：当前生效后端 + 本地模型就绪状态
#[derive(Debug)]
pub struct AudioStatus {
    /// 当前生效后端（None = 无配置且本地模型不在位）
    pub active: Option<ActiveBackend>,
    /// 本地模型文件是否就绪（只查文件不加载）
    pub is_local_ready: bool,
    pub local_model: String,
}

/// 当前生效的后端：谁的配置在干活
#[derive(Debug)]
pub struct ActiveBackend {
    pub id: String,
    pub wire: AudioBackend,
}

/// 能力状态（设置界面展示）：当前生效后端 + 本地模型就绪
/// data_root 是本地模型的查找根（models/asr 在它下面），由调用方传
pub fn status(cfg: &AudioConfig, data_root: &Path) -> AudioStatus {
    AudioStatus {
        active: transcriber_choice::choose_transcriber(cfg, data_root).map(|p| ActiveBackend {
            id: p.id,
            wire: p.wire,
        }),
        is_local_ready: local::is_model_ready(data_root, cfg.local_model_name()),
        local_model: cfg.local_model_name().to_string(),
    }
}
