//! Settings — 用户设置持久化（settings.json；settings.* 的接口在 api/methods）
//!
//! 后端不关心 schema，前端负责校验。后端仅做文件 I/O（原子写）。

use std::path::{Path, PathBuf};

use serde_json::Value;

// ─── 共享状态 ──────────────────────────────────────────────────

#[derive(Clone)]
pub(crate) struct SettingsState {
    pub data_dir: PathBuf,
}

// ─── 读写 ────────────────────────────────────────────────────

pub(crate) fn get(state: &SettingsState) -> Value {
    read_json_file(&state.data_dir)
}

pub(crate) fn set(state: &SettingsState, value: Value) -> Result<(), String> {
    write_json_file(&state.data_dir, &value).map_err(|e| format!("写入 settings.json 失败: {e}"))
}

// ─── 文件 I/O ────────────────────────────────────────────────

const FILENAME: &str = "settings.json";

fn read_json_file(dir: &Path) -> Value {
    let path = dir.join(FILENAME);
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        // 还没写过（第一次打开设置页）给空是常态；其它读不了的原因要留痕
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Value::Object(Default::default());
        }
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "读 settings.json 失败，按空设置回");
            return Value::Object(Default::default());
        }
    };
    match serde_json::from_str(&content) {
        Ok(value) => value,
        // 静默给空会让界面把「读不出来」当成「没设过」，用户保存一次就把原文件盖掉
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "settings.json 解析失败，按空设置回");
            Value::Object(Default::default())
        }
    }
}

fn write_json_file(dir: &Path, value: &Value) -> std::io::Result<()> {
    super::file::write_json_atomic(&dir.join(FILENAME), value).map_err(std::io::Error::other)
}
