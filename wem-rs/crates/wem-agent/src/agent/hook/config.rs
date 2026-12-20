//! 单条 Hook 配置（配置文件形状在 wem-protocol 的 settings/hooks）。

use std::sync::Arc;

use wem_agent_core::agent::hook::{Hook, HookEvent};

#[derive(Debug, Clone)]
pub struct HookConfig {
    pub event: HookEvent,
    /// 要执行的命令（stdin 收 JSON payload）
    pub command: String,
    /// 工具名匹配（PreToolUse/PostToolUse 用，如 "shell_exec"、"file_*"），None = 全部
    pub matcher: Option<String>,
}

impl HookConfig {
    /// 两边都有名字才比 glob；事件不带工具名（Stop）时不过滤
    pub fn matches(&self, tool_name: Option<&str>) -> bool {
        match (&self.matcher, tool_name) {
            (Some(pattern), Some(name)) => glob_match(pattern, name),
            _ => true,
        }
    }
}

impl From<HookConfig> for Hook {
    fn from(config: HookConfig) -> Self {
        // matcher 的语义（glob 整名锚定）归业务：翻成判定闭包交给内核，
        // 内核只调它，不认识 glob
        let applies = config.matcher.clone().map(|pattern| {
            Arc::new(move |tool_name: Option<&str>| match tool_name {
                Some(name) => glob_match(&pattern, name),
                None => true,
            }) as Arc<dyn Fn(Option<&str>) -> bool + Send + Sync>
        });
        Self {
            event: config.event,
            command: config.command,
            applies,
        }
    }
}

/// glob 匹配（matcher 用）：整名锚定——"file_*" 匹配 "file_read" 不匹配
/// "read_file"；要按子串匹配写 "*file*"
fn glob_match(pattern: &str, s: &str) -> bool {
    globset::Glob::new(pattern)
        .ok()
        .map(|g| g.compile_matcher().is_match(s))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use wem_agent_core::agent::hook::{HookDecision, HookEngine};

    fn with_matcher(matcher: Option<&str>) -> HookConfig {
        HookConfig {
            event: HookEvent::PreToolUse,
            command: String::new(),
            matcher: matcher.map(str::to_string),
        }
    }

    #[test]
    fn matcher_filters_by_tool_name_only_when_both_sides_have_one() {
        assert!(with_matcher(None).matches(Some("read_file")));
        assert!(with_matcher(None).matches(None));
        let files = with_matcher(Some("file_*"));
        assert!(files.matches(Some("file_read")));
        assert!(
            !files.matches(Some("read_file")),
            "glob 整名锚定，不按子串匹配"
        );
        assert!(with_matcher(Some("*file*")).matches(Some("read_file")));
        assert!(
            files.matches(None),
            "Stop 事件没有工具名，带 matcher 的也跑"
        );
    }

    /// 翻译成内核形状后语义不变：命中判定进闭包，内核按它过滤
    #[tokio::test]
    async fn translation_keeps_the_matching_semantics() {
        // command 用 exit 2：hook 真跑了就会 Block——matcher 命中与否由闭包决定
        let hook = |matcher: &str| HookConfig {
            event: HookEvent::PreToolUse,
            command: "exit 2".into(),
            matcher: Some(matcher.into()),
        };
        let hit = HookEngine::new(vec![hook("file_*").into()]);
        assert!(matches!(
            hit.run(
                HookEvent::PreToolUse,
                Some("file_read"),
                &serde_json::json!({})
            )
            .await
            .decision,
            HookDecision::Block(_)
        ));
        let miss = HookEngine::new(vec![hook("shell_*").into()]);
        assert!(matches!(
            miss.run(
                HookEvent::PreToolUse,
                Some("read_file"),
                &serde_json::json!({})
            )
            .await
            .decision,
            HookDecision::Pass
        ));
    }
}
