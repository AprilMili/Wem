//! TUI 本地状态（tui-state.json）：跨启动记忆上次会话、命令使用计数、
//! 输入历史与界面主题。

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// 状态文件路径：~/.wem/tui-state.json（跨启动记忆 last_session_id；
/// 与 daemon 数据同根，统一走 paths::data_root）
fn state_file_path() -> std::path::PathBuf {
    wem_layout::data_root().join("tui-state.json")
}

/// TUI 本地状态（接续校验要同时匹配会话存在与文件夹一致；
/// command_stats 驱动命令补全按使用频率排序；
/// history 供 Ctrl+R 历史搜索跨启动使用）。
///
/// 字段名就是 tui-state.json 的键——一次声明，读写共用。写入用 json! 手打
/// 键名、读取用字符串查、字段再声明一遍的话，三处任一漂移都不报错，只是
/// 下次启动悄悄丢了记忆
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct TuiState {
    pub last_session_id: String,
    /// 上次会话的 folder 字符串。None = 没有记忆（旧文件里也可能是空串——
    /// 空串与任何真实 folder 都不相等，接续校验自然不命中）
    pub folder: Option<String>,
    pub command_stats: HashMap<String, u64>,
    pub history: Vec<String>,
    /// 界面主题名（空 = 默认）。TUI 自己的偏好，不进 wem.json
    pub theme: String,
}

/// 全量落盘（id/folder/命令使用计数/输入历史一起写，防互相覆盖）。
/// 写失败不阻断退出——下次启动读不到就是「没有记忆」
pub(crate) fn save_tui_state(
    id: &str,
    folder: &str,
    command_stats: &HashMap<String, u64>,
    history: &[String],
    theme: &str,
) {
    let state = TuiState {
        last_session_id: id.to_string(),
        folder: (!folder.is_empty()).then(|| folder.to_string()),
        command_stats: command_stats.clone(),
        history: history.to_vec(),
        theme: theme.to_string(),
    };
    let path = state_file_path();
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
    if let Ok(body) = serde_json::to_string(&state) {
        let _ = std::fs::write(&path, body);
    }
}

/// 读回本地状态。文件不存在 / 损坏 / 缺字段都回落默认（字段全有 Default），
/// 一条反序列化完成（不逐键 get + 逐字段兜底）
pub(crate) fn load_tui_state() -> TuiState {
    std::fs::read_to_string(state_file_path())
        .ok()
        .and_then(|body| serde_json::from_str(&body).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    /// tui-state 的 schema 只有一份：字段名即 JSON 键，写出去能原样读回来。
    /// 写入手打键名、读取字符串查、字段再声明一遍的话，任一处改名都不报错，
    /// 只是下次启动悄悄丢了记忆
    #[test]
    fn tui_state_round_trips_through_one_schema() {
        let state = super::TuiState {
            last_session_id: "s1".into(),
            folder: Some("/w".into()),
            command_stats: std::collections::HashMap::from([("/help".to_string(), 3u64)]),
            history: vec!["上一句".into()],
            theme: "tokyo".into(),
        };
        let json = serde_json::to_value(&state).expect("TuiState 可序列化");
        for key in [
            "last_session_id",
            "folder",
            "command_stats",
            "history",
            "theme",
        ] {
            assert!(json.get(key).is_some(), "写出缺键 {key}");
        }

        let back: super::TuiState = serde_json::from_value(json).expect("能读回自己写的文件");
        assert_eq!(back.last_session_id, "s1");
        assert_eq!(back.folder.as_deref(), Some("/w"));
        assert_eq!(back.command_stats.get("/help"), Some(&3));
        assert_eq!(back.history, vec!["上一句".to_string()]);
        assert_eq!(back.theme, "tokyo");

        // 旧文件缺字段 / 空对象：回落默认，不 panic
        let partial: super::TuiState =
            serde_json::from_str("{\"theme\":\"fresh\"}").expect("缺字段用默认值补齐");
        assert_eq!(partial.theme, "fresh");
        assert!(partial.last_session_id.is_empty());
        assert!(partial.folder.is_none());
    }
}
