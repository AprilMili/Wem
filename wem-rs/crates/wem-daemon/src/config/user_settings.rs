//! 用户设置的持久化：数据目录下的 settings.json（settings.* 的 RPC 在 api/methods/settings.rs）。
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

/// 读整份设置。没写过是空对象（第一次打开设置页的常态）；读不出或解析不过要
/// 报错：拿空对象顶替会让界面显示成「没设过」，用户一保存就把原文件盖掉
pub(crate) fn get(state: &SettingsState) -> Result<Value, String> {
    read_json_file(&state.data_dir)
}

pub(crate) fn set(state: &SettingsState, value: Value) -> Result<(), String> {
    write_json_file(&state.data_dir, &value).map_err(|e| format!("写入 settings.json 失败: {e}"))
}

// ─── 文件 I/O ────────────────────────────────────────────────

const FILENAME: &str = "settings.json";

fn read_json_file(dir: &Path) -> Result<Value, String> {
    let path = dir.join(FILENAME);
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        // 还没写过（第一次打开设置页）给空是常态
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Value::Object(Default::default()));
        }
        Err(error) => return Err(format!("读取 {} 失败: {error}", path.display())),
    };
    serde_json::from_str(&content).map_err(|error| format!("解析 {} 失败: {error}", path.display()))
}

fn write_json_file(dir: &Path, value: &Value) -> std::io::Result<()> {
    super::file::write_json_atomic(&dir.join(FILENAME), value).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{SettingsState, get, set};

    /// 没写过 = 空对象；写进去再读回来是同一份；坏文件要报错——拿空对象顶替会让
    /// 界面把「读不出来」当成「没设过」，用户保存一次就把原文件盖掉
    #[test]
    fn missing_settings_are_empty_and_a_corrupt_file_is_an_error() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let state = SettingsState {
            data_dir: dir.path().to_path_buf(),
        };

        assert_eq!(get(&state), Ok(json!({})), "还没写过：空设置");

        set(&state, json!({ "theme": "dark" })).expect("写设置");
        assert_eq!(get(&state), Ok(json!({ "theme": "dark" })));

        std::fs::write(dir.path().join("settings.json"), "{ 坏").unwrap();
        let error = get(&state).expect_err("坏文件要报错");
        assert!(error.contains("解析"), "{error}");
    }
}
