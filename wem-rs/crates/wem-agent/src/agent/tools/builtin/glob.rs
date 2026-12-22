//! glob — 按文件名或路径模式找文件（gitignore 感知）。

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::agent::tools::{Tool, ToolContext, ToolResult, parse_tool_args, schema_for};

const MAX_GLOB_RESULTS: usize = 200;

pub(crate) struct Glob;

#[derive(Deserialize, JsonSchema)]
struct GlobArgs {
    /// Glob 模式，如 **/*.rs、src/**/*.ts、**/test_*.py
    pattern: String,
    /// 限定子目录（相对 working dir），可选
    #[serde(default)]
    path: Option<String>,
}

#[async_trait]
impl Tool for Glob {
    fn aliases(&self) -> &'static [&'static str] {
        &["find", "findfiles", "globsearch", "list"]
    }

    fn name(&self) -> &str {
        "glob"
    }
    fn description(&self) -> &str {
        "Find files by name/path pattern (gitignore-aware)"
    }
    fn input_schema(&self) -> serde_json::Value {
        schema_for::<GlobArgs>()
    }
    fn prompt(&self) -> &str {
        "Find files matching a glob pattern.\n\
         **When to use**: Locate files by name/path (not content).\n\
         **Tips**:\n\
         - `**/*.rs` (all Rust), `src/**/*.ts`, `**/test_*.py`.\n\
         - Respects .gitignore and skips hidden files/dirs (.git, .venv, ...).\n\
         - Use `path` to limit to a subdir.\n\
         - For content search, use `grep`."
    }
    fn summary(&self, args: &serde_json::Value, result: &ToolResult) -> String {
        let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("?");
        let n = result
            .content
            .lines()
            .filter(|l| !l.starts_with("..."))
            .count();
        if result.content.starts_with("No files") {
            format!("glob {pattern}：无匹配")
        } else {
            format!("glob {pattern}：{n} 个文件")
        }
    }
    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let args: GlobArgs = match parse_tool_args(args) {
            Ok(a) => a,
            Err(e) => return ToolResult::error(format!("Invalid args: {}", e)),
        };
        let root = match args.path {
            Some(ref p) => ctx.env.working_dir.join(p),
            None => ctx.env.working_dir.clone(),
        };
        let glob = match globset::GlobSet::builder()
            .add(match globset::Glob::new(&args.pattern) {
                Ok(g) => g,
                Err(e) => return ToolResult::error(format!("Invalid pattern: {}", e)),
            })
            .build()
        {
            Ok(g) => g,
            Err(e) => return ToolResult::error(format!("Invalid pattern: {}", e)),
        };
        let cancel = ctx.env.cancel.clone();

        let walked = tokio::task::spawn_blocking(move || {
            let walker = ignore::WalkBuilder::new(&root)
                .hidden(true) // 点目录/点文件跳过（ripgrep 默认语义；.git 不再进搜索面）
                .git_ignore(true)
                .build();
            let mut hits: Vec<String> = Vec::new();
            let mut truncated = false;
            let mut cancelled = false;
            for entry in walker.flatten() {
                if cancel.is_cancelled() {
                    cancelled = true;
                    break;
                }
                if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                let rel = entry.path().strip_prefix(&root).unwrap_or(entry.path());
                if !glob.is_match(rel) {
                    continue;
                }
                let Some(name) = rel.to_str() else { continue };
                // 收满 MAX_GLOB_RESULTS 个之后还有命中才算截断：恰好这么多条的清单是完整的
                if hits.len() >= MAX_GLOB_RESULTS {
                    truncated = true;
                    break;
                }
                hits.push(name.to_string());
            }
            (hits, truncated, cancelled)
        })
        .await;

        let (hits, truncated, cancelled) = match walked {
            Ok(v) => v,
            Err(_) => return ToolResult::error("glob 任务失败".to_string()),
        };
        if hits.is_empty() {
            return ToolResult::ok(if cancelled {
                "已取消。"
            } else {
                "No files matched."
            });
        }
        let mut out = hits.join("\n");
        if truncated {
            out.push_str(&format!(
                "\n... (at least {MAX_GLOB_RESULTS} files, refine pattern)"
            ));
        }
        if cancelled {
            out.push_str("\n(cancelled)");
        }
        ToolResult::ok(out)
    }
}

pub(crate) fn register(reg: &crate::agent::tools::tool_registry::ToolRegistry) {
    reg.register_in(
        crate::agent::tools::tool_source::ToolSource::builtin("search"),
        std::sync::Arc::new(Glob),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests;

    #[tokio::test]
    async fn matches_files_and_reports_none_plainly() {
        let (dir, _sessions_root, ctx) = tests::test_ctx_in_temp_dir();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();
        std::fs::write(dir.path().join("readme.md"), "hi").unwrap();

        let hits = Glob
            .execute(serde_json::json!({ "pattern": "**/*.rs" }), &ctx)
            .await;
        // 输出用平台自己的路径写法（Windows 上是反斜杠）
        assert_eq!(
            hits.content,
            std::path::Path::new("src")
                .join("main.rs")
                .to_string_lossy()
        );

        let sub = Glob
            .execute(serde_json::json!({ "pattern": "*.md", "path": "." }), &ctx)
            .await;
        assert_eq!(sub.content, "readme.md");

        let none = Glob
            .execute(serde_json::json!({ "pattern": "**/*.zip" }), &ctx)
            .await;
        assert_eq!(none.content, "No files matched.");
    }

    /// 截断只发生在「收到上限之后还有命中」时：结果仍带提示，模型据此收窄模式
    #[tokio::test]
    async fn an_over_limit_result_is_marked_as_truncated() {
        let (dir, _sessions_root, ctx) = tests::test_ctx_in_temp_dir();
        for index in 0..=MAX_GLOB_RESULTS {
            std::fs::write(dir.path().join(format!("f{index:04}.txt")), "x").unwrap();
        }

        let out = Glob
            .execute(serde_json::json!({ "pattern": "*.txt" }), &ctx)
            .await;
        assert_eq!(
            out.content
                .lines()
                .filter(|line| !line.starts_with("..."))
                .count(),
            MAX_GLOB_RESULTS
        );
        assert!(
            out.content.ends_with(&format!(
                "... (at least {MAX_GLOB_RESULTS} files, refine pattern)"
            )),
            "{}",
            out.content
        );
    }

    #[tokio::test]
    async fn a_bad_pattern_is_reported_as_an_error() {
        let (_dir, _sessions_root, ctx) = tests::test_ctx_in_temp_dir();
        let out = Glob
            .execute(serde_json::json!({ "pattern": "[" }), &ctx)
            .await;
        assert!(out.is_error(), "{:?}", out);
        assert!(out.content.contains("Invalid pattern"), "{:?}", out);
    }
}
