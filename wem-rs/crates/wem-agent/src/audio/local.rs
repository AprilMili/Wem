//! 本地语音模型：模型文件在不在（只查文件，不加载）
//!
//! 模型手动放置（第一版约定，自动下载等分发阶段）；数据根由调用方传，这里不认识布局：
//!   ~/.wem/models/asr/<provider.model>/model.int8.onnx   （SenseVoice int8）
//!   ~/.wem/models/asr/<provider.model>/tokens.txt
//!   ~/.wem/models/asr/vad/silero_vad.onnx                 （VAD，固定路径）
//! 下载源：ModelScope/HuggingFace 的 sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17
//! 与 silero_vad 发布包。

use std::path::{Path, PathBuf};

use crate::audio::AudioProvider;

// ─── 模型路径 ──────────────────────────────────────────────────

fn models_root(data_root: &Path) -> PathBuf {
    data_root.join("models").join("asr")
}

/// 按约定解析模型文件三件套；任一缺失返回带放置说明的错误
fn resolve_model_files(
    data_root: &Path,
    provider: &AudioProvider,
) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let root = models_root(data_root);
    let dir = root.join(&provider.model);
    let model = dir.join("model.int8.onnx");
    let tokens = dir.join("tokens.txt");
    let vad = root.join("vad").join("silero_vad.onnx");
    let missing: Vec<String> = [(&model, "模型"), (&tokens, "词表"), (&vad, "VAD 模型")]
        .iter()
        .filter(|(p, _)| !p.exists())
        .map(|(p, what)| format!("{what}: {}", p.display()))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "本地语音模型未就绪（{}）。放置约定：~/.wem/models/asr/{}/model.int8.onnx 与 tokens.txt，\
             以及 ~/.wem/models/asr/vad/silero_vad.onnx。\
             模型包：sherpa-onnx-sense-voice-zh-en-ja-ko-yue-2024-07-17（ModelScope 可下）",
            missing.join("、"),
            provider.model,
        ));
    }
    Ok((model, tokens, vad))
}

// ─── 状态查询 ──────────────────────────────────────────────────

fn local_provider(model_name: &str) -> AudioProvider {
    AudioProvider {
        id: String::new(),
        wire: crate::audio::AudioBackend::Local,
        base_url: String::new(),
        api_key: None,
        env_key: None,
        model: model_name.to_string(),
    }
}

/// 本地模型是否就绪（不加载，只查文件）
pub(super) fn is_model_ready(data_root: &Path, model_name: &str) -> bool {
    resolve_model_files(data_root, &local_provider(model_name)).is_ok()
}
