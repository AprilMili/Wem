//! 语音后端的投影：audio.status 的返回。
//!
//! 生效后端的方言是 settings 里的 AudioBackend（配置文件与线上同一份枚举）。

use wem_protocol::wire::agent::audio::{ActiveBackendView, AudioStatus};

/// 语音后端状态 → 线上形状：生效后端逐档翻，本地就绪原样带走
pub(crate) fn audio_status_view(status: &wem_agent::audio::AudioStatus) -> AudioStatus {
    AudioStatus {
        active: status.active.as_ref().map(|active| ActiveBackendView {
            id: active.id.clone(),
            wire: match active.wire {
                wem_agent::audio::AudioBackend::Openai => {
                    wem_protocol::settings::AudioBackend::Openai
                }
                wem_agent::audio::AudioBackend::Local => {
                    wem_protocol::settings::AudioBackend::Local
                }
            },
        }),
        is_local_ready: status.is_local_ready,
        local_model: status.local_model.clone(),
    }
}
