//! grep — 按正则搜文件内容（gitignore 感知）。

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::agent::tools::{Tool, ToolContext, ToolResult, parse_tool_args, schema_for};

/// 单文件读取上限（超过跳过：生成代码、压缩产物不搜）
const MAX_FILE_BYTES: u64 = 5 * 1024 * 1024;
/// 结果上限的缺省值（模型不传 head_limit 时）：够看清一处改动的全部命中，
/// 又不至于把一条工具结果撑爆上下文
const DEFAULT_HEAD_LIMIT: usize = 250;

pub(crate) struct Grep;

#[derive(Deserialize, JsonSchema)]
struct GrepArgs {
    /// 正则模式（如 fn main 字面量，\bfoo\b 词边界）
    pattern: String,
    /// 限定文件 glob（如 *.rs），可选
    #[serde(default)]
    glob: Option<String>,
    /// 限定子目录，可选
    #[serde(default)]
    path: Option<String>,
    /// 上下文行数：匹配行前后各带 N 行（默认 0 = 只显示匹配行；仅 content 模式）
    #[serde(default)]
    context: Option<usize>,
    /// 输出模式：content（默认，file:line: 文本）/ files_with_matches（文件清单）/ count（每文件命中数）
    #[serde(default)]
    output_mode: Option<String>,
    /// 大小写不敏感（默认 false）
    #[serde(default)]
    case_insensitive: Option<bool>,
    /// 结果上限（默认 250；files/count 模式按文件数、content 模式按行数）
    #[serde(default)]
    head_limit: Option<usize>,
    /// 跳过前 N 条匹配，再从那里应用 head_limit（翻页：截断提示给的 offset）
    #[serde(default)]
    offset: Option<usize>,
}

#[async_trait]
impl Tool for Grep {
    fn aliases(&self) -> &'static [&'static str] {
        &["search", "ripgrep", "rg", "grepsearch", "searchfiles"]
    }

    fn name(&self) -> &str {
        "grep"
    }
    fn description(&self) -> &str {
        "Search file contents by regex (gitignore-aware)"
    }
    fn input_schema(&self) -> serde_json::Value {
        schema_for::<GrepArgs>()
    }
    fn prompt(&self) -> &str {
        "Search file contents by regex.\n\
         **When to use**: Find where text/pattern appears in files.\n\
         **Tips**:\n\
         - `pattern` is a regex (`fn main` literal, `\\bfoo\\b` word boundary); \
           set `case_insensitive` for case-insensitive search.\n\
         - `output_mode`: `content` (default, `file:line: text`), `files_with_matches` \
           (file list — cheapest way to answer \"which files use X\"), `count` (per-file counts).\n\
         - `glob` limits file types (e.g. `*.rs`); `path` limits to a subdir.\n\
         - `context` (N) shows N lines before/after each match.\n\
         - `head_limit` caps results (default 250). When truncated it says so — page with \
           `offset` or narrow the pattern instead of raising the cap.\n\
         - `offset` skips the first N matches before `head_limit` applies: page through a \
           long hit list with the offset the truncation note gives.\n\
         - Respects .gitignore and skips hidden files/dirs."
    }
    fn summary(&self, args: &serde_json::Value, result: &ToolResult) -> String {
        let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("?");
        if result.is_error() {
            return format!("grep {pattern} 失败");
        }
        // 末行的统计提示（"... N hits total ..."）优先；否则粗数行
        if let Some(last) = result.content.lines().last()
            && let Some(rest) = last.strip_prefix("... ")
        {
            return format!("grep {pattern}：{rest}");
        }
        let n = result.content.lines().filter(|l| l.contains(':')).count();
        format!("grep {pattern}：{n} 处命中")
    }
    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let args: GrepArgs = match parse_tool_args(args) {
            Ok(a) => a,
            Err(e) => return ToolResult::error(format!("Invalid args: {}", e)),
        };
        let mode = args.output_mode.clone().unwrap_or_else(|| "content".into());
        if !matches!(mode.as_str(), "content" | "files_with_matches" | "count") {
            return ToolResult::error(format!(
                "Invalid output_mode '{mode}': use content, files_with_matches, or count"
            ));
        }
        let limit = args.head_limit.unwrap_or(DEFAULT_HEAD_LIMIT).max(1);
        let offset = args.offset.unwrap_or(0);
        let next_offset = offset + limit;
        let re = match regex::RegexBuilder::new(&args.pattern)
            .case_insensitive(args.case_insensitive.unwrap_or(false))
            .build()
        {
            Ok(r) => r,
            Err(e) => return ToolResult::error(format!("Invalid regex: {}", e)),
        };
        let root = match args.path {
            Some(ref p) => ctx.env.working_dir.join(p),
            None => ctx.env.working_dir.clone(),
        };
        let file_glob = match args.glob {
            Some(ref g) => globset::GlobSet::builder()
                .add(match globset::Glob::new(g) {
                    Ok(glob) => glob,
                    Err(e) => return ToolResult::error(format!("Invalid glob: {}", e)),
                })
                .build()
                .ok(),
            None => None,
        };
        let ctx_lines = args.context.unwrap_or(0);
        let cancel = ctx.env.cancel.clone();

        // 遍历 + 读取整体进阻塞线程：不占 runtime worker；块内周期检查取消
        let searched = tokio::task::spawn_blocking(move || {
            let walker = ignore::WalkBuilder::new(&root)
                .hidden(true) // 点目录/点文件跳过（.git 不再进搜索面）
                .git_ignore(true)
                .build();
            let mut hits: Vec<String> = Vec::new(); // content 模式
            let mut files: Vec<String> = Vec::new(); // files_with_matches 模式
            let mut counts: Vec<(String, usize)> = Vec::new(); // count 模式
            let mut total = 0usize;
            let mut truncated = false;
            let mut cancelled = false;
            let mut skip = offset;

            'outer: for entry in walker.flatten() {
                if cancel.is_cancelled() {
                    cancelled = true;
                    break;
                }
                if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
                    continue;
                }
                // 单文件上限：超大文件（生成代码/压缩产物）跳过
                if entry
                    .metadata()
                    .map(|m| m.len() > MAX_FILE_BYTES)
                    .unwrap_or(false)
                {
                    continue;
                }
                let rel = entry.path().strip_prefix(&root).unwrap_or(entry.path());
                if let Some(ref fg) = file_glob
                    && !fg.is_match(rel)
                {
                    continue;
                }
                let Ok(content) = std::fs::read_to_string(entry.path()) else {
                    continue;
                };
                let rel_s = rel.to_str().unwrap_or("?").to_string();
                let lines: Vec<&str> = content.lines().collect();
                let mut file_hits = 0usize;
                for (i, line) in lines.iter().enumerate() {
                    if !re.is_match(line) {
                        continue;
                    }
                    file_hits += 1;
                    total += 1;
                    match mode.as_str() {
                        "files_with_matches" => {
                            // 跳过的不进清单；收满 limit 个之后又撞上命中，才是真截断
                            if skip > 0 {
                                skip -= 1;
                            } else if files.len() >= limit {
                                truncated = true;
                            } else {
                                files.push(rel_s.clone());
                            }
                            break; // 每文件一次
                        }
                        "count" => {}
                        _ => {
                            if skip > 0 {
                                skip -= 1;
                            } else if hits.len() < limit {
                                if ctx_lines == 0 {
                                    let snippet = if line.len() > 200 {
                                        format!("{}...", &line[..line.floor_char_boundary(200)])
                                    } else {
                                        line.to_string()
                                    };
                                    hits.push(format!("{}:{}: {}", rel_s, i + 1, snippet));
                                } else {
                                    // 带上下文：命中行标 >，上下文行标 -
                                    let start = i.saturating_sub(ctx_lines);
                                    let end = (i + ctx_lines + 1).min(lines.len());
                                    let mut block = String::new();
                                    for (j, l) in lines.iter().enumerate().take(end).skip(start) {
                                        let marker = if j == i { ">" } else { "-" };
                                        block.push_str(&format!(
                                            "{rel_s}:{}: {marker} {}\n",
                                            j + 1,
                                            l
                                        ));
                                    }
                                    hits.push(block.trim_end().to_string());
                                }
                            } else {
                                truncated = true;
                            }
                        }
                    }
                }
                if mode == "count" && file_hits > 0 {
                    // 同 files 模式：跳过的不进清单，收满之后再撞上命中才算截断
                    if skip > 0 {
                        skip -= 1;
                    } else if counts.len() >= limit {
                        truncated = true;
                    } else {
                        counts.push((rel_s, file_hits));
                    }
                }
                if truncated {
                    break 'outer;
                }
            }
            (mode, hits, files, counts, total, truncated, cancelled)
        })
        .await;

        let (mode, hits, files, counts, total, truncated, cancelled) = match searched {
            Ok(v) => v,
            Err(_) => return ToolResult::error("grep 任务失败".to_string()),
        };

        // 按模式组装输出。截断时只说「还有更多」：提前停在哪由命中的位置决定，
        // 报出来的数字不是真总数（拿它当总数看会误判「只有这些」）
        let mut out = match mode.as_str() {
            "files_with_matches" => files.join("\n"),
            "count" => {
                let mut s = counts
                    .iter()
                    .map(|(f, n)| format!("{f}: {n}"))
                    .collect::<Vec<_>>()
                    .join("\n");
                if !s.is_empty() {
                    // 汇总只算清单里的文件：offset 跳过的和截断时撞上的那个都不在清单里
                    let listed: usize = counts.iter().map(|(_, n)| n).sum();
                    s.push_str(&format!(
                        "\n({listed} matches across {} files)",
                        counts.len()
                    ));
                }
                s
            }
            _ => hits.join("\n"),
        };
        if out.is_empty() {
            out = if cancelled {
                "已取消。".to_string()
            } else if offset > 0 {
                // 翻页翻过了头：说清这一页之后没有了，不冒充整个搜索没有命中
                format!("No matches beyond offset {offset}.")
            } else {
                "No matches.".to_string()
            };
        } else if truncated {
            out.push_str(&format!(
                "\n... 还有更多命中，只列出前 {limit} 条——用 offset={next_offset} 继续翻页，或 narrow the pattern 缩小范围"
            ));
        } else if total > 0 && mode == "content" {
            // count 模式自己的汇总在正文里（每条给的是命中数），files 模式的清单就是全部
            out.push_str(&format!("\n... {total} hits total"));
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
        std::sync::Arc::new(Grep),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests;

    /// 三种输出模式各自的形状：content 带行号、files_with_matches 只有清单、
    /// count 带每文件命中数与汇总
    #[tokio::test]
    async fn output_modes_shape_the_result() {
        let (dir, _sessions_root, ctx) = tests::test_ctx_in_temp_dir();
        std::fs::write(dir.path().join("a.txt"), "needle\nother\nneedle\n").unwrap();
        std::fs::write(dir.path().join("b.txt"), "nothing\n").unwrap();

        let content = Grep
            .execute(serde_json::json!({ "pattern": "needle" }), &ctx)
            .await;
        assert_eq!(
            content.content,
            "a.txt:1: needle\na.txt:3: needle\n... 2 hits total"
        );

        let files = Grep
            .execute(
                serde_json::json!({ "pattern": "needle", "output_mode": "files_with_matches" }),
                &ctx,
            )
            .await;
        assert_eq!(files.content, "a.txt", "文件清单本身就是全部，没有额外汇总");

        let counts = Grep
            .execute(
                serde_json::json!({ "pattern": "needle", "output_mode": "count" }),
                &ctx,
            )
            .await;
        assert_eq!(counts.content, "a.txt: 2\n(2 matches across 1 files)");
    }

    /// 超过 head_limit 时明说还有更多，且不假装报出的数字是总数
    #[tokio::test]
    async fn a_truncated_result_says_there_is_more() {
        let (dir, _sessions_root, ctx) = tests::test_ctx_in_temp_dir();
        std::fs::write(dir.path().join("a.txt"), "needle\nneedle\n").unwrap();

        let out = Grep
            .execute(
                serde_json::json!({ "pattern": "needle", "head_limit": 1 }),
                &ctx,
            )
            .await;

        assert_eq!(
            out.content,
            "a.txt:1: needle\n... 还有更多命中，只列出前 1 条——用 offset=1 继续翻页，或 narrow the pattern 缩小范围"
        );
    }

    /// offset 跳过前 N 条匹配：列出的从第 N+1 条起，总数仍是整个搜索的命中数
    #[tokio::test]
    async fn offset_skips_the_first_matches() {
        let (dir, _sessions_root, ctx) = tests::test_ctx_in_temp_dir();
        let body: String = (1..=5).map(|i| format!("needle {i}\n")).collect();
        std::fs::write(dir.path().join("a.txt"), body).unwrap();

        let out = Grep
            .execute(
                serde_json::json!({ "pattern": "needle", "offset": 2 }),
                &ctx,
            )
            .await;

        assert_eq!(
            out.content,
            "a.txt:3: needle 3\na.txt:4: needle 4\na.txt:5: needle 5\n... 5 hits total"
        );
    }

    /// offset + head_limit 是一页：先跳过、再取 limit 条，截断提示给下一页的 offset
    #[tokio::test]
    async fn offset_with_head_limit_pages_through_the_hits() {
        let (dir, _sessions_root, ctx) = tests::test_ctx_in_temp_dir();
        let body: String = (1..=5).map(|i| format!("needle {i}\n")).collect();
        std::fs::write(dir.path().join("a.txt"), body).unwrap();

        let out = Grep
            .execute(
                serde_json::json!({ "pattern": "needle", "offset": 1, "head_limit": 2 }),
                &ctx,
            )
            .await;

        assert_eq!(
            out.content,
            "a.txt:2: needle 2\na.txt:3: needle 3\n... 还有更多命中，只列出前 2 条——用 offset=3 继续翻页，或 narrow the pattern 缩小范围"
        );
    }

    /// offset 翻过了头：说清这一页之后没有了，不冒充整个搜索没有命中
    #[tokio::test]
    async fn offset_past_the_end_does_not_read_as_no_matches() {
        let (dir, _sessions_root, ctx) = tests::test_ctx_in_temp_dir();
        std::fs::write(dir.path().join("a.txt"), "needle\n").unwrap();

        let out = Grep
            .execute(
                serde_json::json!({ "pattern": "needle", "offset": 9 }),
                &ctx,
            )
            .await;

        assert_eq!(out.content, "No matches beyond offset 9.");
    }

    /// 写错的模式与正则各报各的错，且不启动遍历
    #[tokio::test]
    async fn bad_patterns_are_rejected_before_walking() {
        let (_dir, _sessions_root, ctx) = tests::test_ctx_in_temp_dir();
        let bad_regex = Grep
            .execute(serde_json::json!({ "pattern": "(" }), &ctx)
            .await;
        assert!(bad_regex.is_error(), "{:?}", bad_regex);
        assert!(
            bad_regex.content.contains("Invalid regex"),
            "{:?}",
            bad_regex
        );

        let bad_mode = Grep
            .execute(
                serde_json::json!({ "pattern": "x", "output_mode": "lines" }),
                &ctx,
            )
            .await;
        assert!(bad_mode.is_error(), "{:?}", bad_mode);
        assert!(
            bad_mode.content.contains("Invalid output_mode"),
            "{:?}",
            bad_mode
        );
    }
}
