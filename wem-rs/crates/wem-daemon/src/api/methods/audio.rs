//! audio.*：语音识别的状态与配置读写。
//!
//! 薄分发：解参数 → 读配置快照 → 调 wem_agent::audio 统一接口 → 错误映射。
//! 选后端 / key 解析 / 大小校验 / wire 路由的策略全部在 core。
//! config.read/write 与 agent.config.* 同一表单语义：api_key 打码外泄、写回时
//! 打码值还原旧 key，原子落盘后同步刷新内存快照。

use serde_json::{Value, json};

use wem_protocol::wire::agent::audio::{AudioConfigSummary, AudioSectionView};

use super::secrets::{mask_secrets, restore_api_keys};
use crate::DaemonState;
use crate::api::error::AppError;
use crate::api::wire::projection::outbound::audio_status_view;
use crate::api::wire::reply::{decode, to_value};

pub(crate) fn status() -> Result<Value, AppError> {
    let cfg = crate::config::file::load();
    let audio = crate::config::translate::audio_config(&cfg.audio);
    // 本地模型的查找根是本机的布局，daemon 算好交给它
    to_value(audio_status_view(&wem_agent::audio::status(
        &audio,
        &wem_layout::data_root(),
    )))
}

/// audio.config.read：语音配置表单数据源（api_key 打码成 ***尾4，原文不外泄）
pub(crate) async fn config_read() -> Result<Value, AppError> {
    let mut full = crate::api::blocking(|| {
        crate::config::file::read_config_value().map_err(AppError::Internal)
    })
    .await?;
    if let Some(audio) = full.get_mut("audio") {
        mask_secrets(audio);
    }
    to_value(AudioSectionView {
        audio: full.get("audio").cloned().unwrap_or(json!({})),
    })
}

/// audio.config.write：只覆盖 audio.providers / audio.default 两个字段，文件其余
/// 内容原样保留。api_key 打码值（*** 开头）还原成旧值后原子落盘，同步刷新内存快照
pub(crate) async fn config_write(
    params: &Value,
    state: &std::sync::Arc<DaemonState>,
) -> Result<Value, AppError> {
    #[derive(serde::Deserialize)]
    struct WriteParams {
        audio: Value,
    }
    let p: WriteParams = decode(params)?;
    let state = state.clone();
    // 与 agent.config.write 共用同一提交顺序（构建并应用 → 落盘 → 失败回滚）；
    // apply 已同步 state.audio，这里不再自己写一遍
    // 读全文、构建、写回都是同步文件 IO：挪到阻塞线程，不占 async worker
    let (cfg, _) = crate::api::blocking(move || {
        crate::config::commit::edit_section(&state, "audio", |old, new| {
            if let Some(providers) = p.audio.get("providers").cloned() {
                let mut providers = providers;
                if let Some(arr) = providers.as_array_mut() {
                    restore_api_keys(arr, old);
                }
                new["providers"] = providers;
            }
            if let Some(d) = p.audio.get("default") {
                new["default"] = d.clone();
            }
            Ok(())
        })
        .map_err(AppError::BadRequest)
    })
    .await?;
    let count = cfg.audio.providers.len();
    let active = cfg.audio.active().map(|p| p.id.clone());
    to_value(AudioConfigSummary {
        ok: true,
        provider_count: count,
        active,
    })
}
