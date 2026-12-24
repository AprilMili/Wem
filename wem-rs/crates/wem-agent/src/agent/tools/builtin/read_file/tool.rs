//! read_file — 按行号视图读文件；图片走多模态通道。
//!
//! 声明、分页与超长行策略、Tool 与 FsTool 实现、注册入口。

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::agent::tools::paths::resolve_path;
use crate::agent::tools::{FsTool, Tool, ToolContext, ToolResult, parse_tool_args, schema_for};
use wem_agent_core::model::vocabulary::{ContentBlock, Tag};

use super::lines::read_one;

/// read_file 缺省分页上限（不显式传 limit 时的最大行数）。4000 行让常见源文件
/// 一趟读完，省一次续读往返；再大就超出「一次看清一个文件」的用途，且单次结果
/// 的大小防线在单行截断（MAX_LINE_CHARS）与组装出口的 tool_result 字节上限
pub(super) const DEFAULT_MAX_LINES: usize = 4000;
/// 单行显示上限（超长行截断——压缩产物一行几 MB）
pub(super) const MAX_LINE_CHARS: usize = 2000;
/// 单次调用最多读几个文件：多文件一次取省掉每轮一次完整请求；再多是手滑
const MAX_FILES_PER_READ: usize = 10;

pub(crate) fn register(reg: &crate::agent::tools::tool_registry::ToolRegistry) {
    reg.register_fs(FileRead);
}

pub(crate) struct FileRead;

#[derive(Deserialize, JsonSchema)]
struct FileReadArgs {
    /// Files to read (1..=10). Several files = one call, not several calls
    files: Vec<FileReadEntry>,
}

#[derive(Deserialize, JsonSchema)]
struct FileReadEntry {
    /// File path (absolute or relative to working dir)
    path: String,
    /// Start line (1-based, default 1). For a path under this session's tool-artifact
    /// dir (spilled tool output) offset counts characters instead of lines
    #[serde(default)]
    offset: Option<usize>,
    /// Max lines to read (default 4000). For a tool artifact: max characters
    /// (default 8000, never more than one tool result may carry)
    #[serde(default)]
    limit: Option<usize>,
    /// 带行号前缀（默认 true）。行号是给编辑定位用的；只读文档、日志这类
    /// 不按行改的内容时关掉，省每行的行号 token
    #[serde(default)]
    line_numbers: Option<bool>,
}

#[async_trait]
impl Tool for FileRead {
    /// 结果只由「这一个文件的当前内容」决定：同参数重复读到逐字相同的正文时
    /// 可以折掉后几份（grep/glob 耦合整个工作区，不在此列）
    fn repeat_safe(&self) -> bool {
        true
    }

    /// 模型在不同框架的训练下会把读文件叫成 read / cat / view / file_read
    fn aliases(&self) -> &'static [&'static str] {
        &["fileread", "read", "cat", "view"]
    }

    fn name(&self) -> &str {
        "read_file"
    }

    /// 规范形状是 files 数组；模型常给单数 path / file_path（offset/limit/line_numbers 一并搬进首项）
    fn normalize_input(&self, args: &mut serde_json::Value) -> Option<String> {
        let object = args.as_object_mut()?;
        if object.contains_key("files") {
            return None;
        }
        let path = object
            .remove("path")
            .or_else(|| object.remove("file_path"))?;
        let mut entry = serde_json::Map::new();
        entry.insert("path".into(), path);
        for key in ["offset", "limit", "line_numbers"] {
            if let Some(value) = object.remove(key) {
                entry.insert(key.into(), value);
            }
        }
        object.insert(
            "files".into(),
            serde_json::Value::Array(vec![serde_json::Value::Object(entry)]),
        );
        Some("单数 path 已按 files[0] 处理".to_string())
    }
    fn description(&self) -> &str {
        "Read file content (line numbers by default)"
    }
    fn input_schema(&self) -> serde_json::Value {
        schema_for::<FileReadArgs>()
    }
    fn prompt(&self) -> &str {
        "Read file content from disk, with line numbers by default.\n\
         **When to use**: Inspect file content before editing, or answer questions about files.\n\
         **Tips**:\n\
         - `files` is an array (1..=10 entries): read several files in ONE call, not one call \
           per file. Each entry: `path` plus optional `offset` / `limit` / `line_numbers`.\n\
         - Paths are relative to the working dir, or absolute.\n\
         - Use `offset` and `limit` to read specific line ranges for large files.\n\
         - Output format: `<line_no>\\t<content>` (1-based). Reference line numbers when using apply_patch.\n\
         - Set `line_numbers: false` on an entry for the raw content without the prefix — \
           for docs and logs you only read, never edit by line; there the prefix is pure token overhead.\n\
         - A path under this session's tool-artifact dir (spilled tool output) is read by \
           character range instead of lines: `offset`/`limit` count characters, and the result \
           says which range you got plus the offset to continue from.\n\
         - Image files (png/jpg/jpeg/gif/webp) are returned as images when the current \
           model accepts images (snapshot into session images; oversized ones are \
           auto-downscaled at projection; hard gate 50 MB); non-vision models get a text \
           summary instead; offset/limit do not apply to them.\n\
         - Always read before editing to ensure accurate changes."
    }

    fn summary(&self, args: &serde_json::Value, result: &ToolResult) -> String {
        let files: Vec<&str> = args
            .get("files")
            .and_then(|v| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|entry| entry.get("path").and_then(|v| v.as_str()))
                    .collect()
            })
            .unwrap_or_default();
        let head = files.first().copied().unwrap_or("?");
        if result.is_error() {
            return match files.len() {
                0 | 1 => format!("读取 {head} 失败"),
                n => format!("读取 {n} 个文件失败"),
            };
        }
        let lines = result.content.lines().count();
        if result.images.is_empty() {
            match files.len() {
                0 | 1 => format!("读取 {head}（{lines} 行）"),
                n => format!("读取 {head} 等 {n} 个文件（{lines} 行）"),
            }
        } else {
            match files.len() {
                0 | 1 => format!("读取图片 {head}"),
                n => format!("读取 {n} 个文件（含图片）"),
            }
        }
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let args: FileReadArgs = match parse_tool_args(args) {
            Ok(a) => a,
            Err(e) => return ToolResult::error(format!("Invalid args: {}", e)),
        };
        if args.files.is_empty() {
            return ToolResult::error("Invalid args: files is empty (give 1..=10 entries)");
        }
        if args.files.len() > MAX_FILES_PER_READ {
            return ToolResult::error(format!(
                "Too many files in one call ({}), max {MAX_FILES_PER_READ}",
                args.files.len()
            ));
        }
        let batch = args.files.len() > 1;

        let mut out = String::new();
        let mut images: Vec<ContentBlock> = Vec::new();
        // 读完成功的事实随结果落账：逐文件各一条（见 file_facts）
        let mut tags: Vec<Tag> = Vec::new();
        let mut failures = 0usize;
        // 全部来源都是本会话的落盘产物时，这段正文已经是 artifact 的一份副本，
        // 执行器不会再落盘（见 ToolResult::from_artifact）
        let mut from_artifact = true;
        for entry in &args.files {
            let path = resolve_path(&entry.path, &ctx.env.working_dir);
            from_artifact &= ctx.artifacts.is_artifact(&path);
            // 多文件时每段打头写路径：否则读回几段正文分不清谁是谁
            if batch {
                out.push_str(&format!("=== {} ===\n", entry.path));
            }
            match read_one(
                ctx,
                &path,
                entry.offset,
                entry.limit,
                entry.line_numbers.unwrap_or(true),
            )
            .await
            {
                Ok(mut section) => {
                    out.push_str(&section.text);
                    images.append(&mut section.images);
                    tags.extend(section.seen);
                }
                Err(message) => {
                    // 逐文件失败不拖垮整批：其余文件照常读（与 apply_patch 同一纪律）
                    failures += 1;
                    out.push_str(&message);
                    out.push('\n');
                }
            }
        }
        if failures == args.files.len() {
            return ToolResult::soft_error(out.trim_end().to_string());
        }
        let mut result = if images.is_empty() {
            ToolResult::ok(out)
        } else {
            ToolResult::ok_with_images(out, images)
        };
        result.from_artifact = from_artifact;
        result.tags = tags;
        result
    }
}

impl FsTool for FileRead {
    fn path_targets(&self, args: &serde_json::Value, working_dir: &Path) -> Vec<PathBuf> {
        // 权限引擎要对整批路径做规则匹配（一个都不能漏）
        args.get("files")
            .and_then(|v| v.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|entry| entry.get("path").and_then(|v| v.as_str()))
                    .map(|p| resolve_path(p, working_dir))
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool() -> FileRead {
        FileRead
    }

    #[test]
    fn single_path_is_normalized_into_files() {
        let tool = tool();
        let mut args = serde_json::json!({"path": "a.rs", "offset": 5, "line_numbers": false});
        let note = tool.normalize_input(&mut args).expect("应搬移");
        assert!(note.contains("files[0]"));
        assert_eq!(args["files"][0]["path"], "a.rs");
        assert_eq!(args["files"][0]["offset"], 5);
        assert_eq!(args["files"][0]["line_numbers"], false);
        assert!(args.get("path").is_none(), "旧键应被搬走");

        let mut already = serde_json::json!({"files": [{"path": "a.rs"}]});
        assert!(tool.normalize_input(&mut already).is_none());
    }
    use crate::tests;

    /// 落盘产物读回来要标成「已经是落盘内容」（执行器据此不再落盘），普通文件
    /// 不标；一个调用里混着普通文件时也不算——那段正文不是某份落盘内容的副本
    #[tokio::test]
    async fn reading_a_session_artifact_is_marked_and_a_plain_file_is_not() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        std::fs::write(dir.path().join("plain.txt"), "hello\n").unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = tests::test_ctx(dir.path(), sessions_root.path());
        // 与生产同一条路落一份 artifact：路径落在本会话的 session_dir/tools 下
        let mut spilled = ToolResult::ok("x".repeat(100));
        spilled.spill(ctx.artifacts.as_ref()).await;
        let artifact_path = spilled.artifact.expect("应落盘").path;

        let read = |paths: Vec<&str>| {
            let files: Vec<serde_json::Value> = paths
                .into_iter()
                .map(|path| serde_json::json!({ "path": path }))
                .collect();
            serde_json::json!({ "files": files })
        };
        let artifact_only = tool().execute(read(vec![&artifact_path]), &ctx).await;
        let plain_only = tool().execute(read(vec!["plain.txt"]), &ctx).await;
        let mixed = tool()
            .execute(read(vec![&artifact_path, "plain.txt"]), &ctx)
            .await;

        assert!(
            !artifact_only.is_error(),
            "artifact 应能读回：{}",
            artifact_only.content
        );
        assert!(
            artifact_only.from_artifact,
            "读 artifact 的结果不再二次落盘"
        );
        assert!(!plain_only.from_artifact, "普通文件照常走在落盘阈值上");
        assert!(
            !mixed.from_artifact,
            "混着普通文件时，这段正文不是某份落盘内容的副本"
        );
    }

    /// 缺省分页：一趟读满 DEFAULT_MAX_LINES 行，并写明续读方式（超限不静默截断）
    #[tokio::test]
    async fn default_paging_reads_one_batch_and_tells_how_to_continue() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let total = DEFAULT_MAX_LINES + 10;
        let body: String = (1..=total).map(|line| format!("line {line}\n")).collect();
        std::fs::write(dir.path().join("big.txt"), body).unwrap();

        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = tests::test_ctx(dir.path(), sessions_root.path());
        let result = tool()
            .execute(serde_json::json!({"files": [{"path": "big.txt"}]}), &ctx)
            .await;

        assert!(
            result.content.starts_with("   1\tline 1\n"),
            "{}",
            result.content
        );
        assert!(
            result.content.contains(&format!(
                "(showing lines 1-{DEFAULT_MAX_LINES} of {total}; use offset={} to continue)",
                DEFAULT_MAX_LINES + 1
            )),
            "{}",
            result.content
        );
        assert_eq!(result.content.lines().count(), DEFAULT_MAX_LINES + 1);
    }

    /// line_numbers 两态：缺省带行号前缀（编辑定位用），关掉后是纯正文
    #[tokio::test]
    async fn line_numbers_off_returns_raw_content_and_default_keeps_the_prefix() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        std::fs::write(dir.path().join("a.txt"), "l1\nl2\n").unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = tests::test_ctx(dir.path(), sessions_root.path());

        let numbered = tool()
            .execute(serde_json::json!({"files": [{"path": "a.txt"}]}), &ctx)
            .await;
        assert_eq!(numbered.content, "   1\tl1\n   2\tl2\n");

        let raw = tool()
            .execute(
                serde_json::json!({"files": [{"path": "a.txt", "line_numbers": false}]}),
                &ctx,
            )
            .await;
        assert_eq!(raw.content, "l1\nl2\n");
    }

    /// 二进制落盘产物（save_binary 的图片）与文本产物同住一个目录：图片仍走图片
    /// 通道，不能被按字符范围当正文读成一坨乱码
    #[tokio::test]
    async fn binary_artifact_still_goes_through_the_image_channel() {
        let (_work_dir, sessions_root, ctx) = tests::test_ctx_in_temp_dir();
        let tools_dir = sessions_root.path().join(&ctx.ident.scope_id).join("tools");
        std::fs::create_dir_all(&tools_dir).unwrap();
        let path = tools_dir.join("shot.png");
        image::RgbaImage::from_pixel(4, 3, image::Rgba([1, 2, 3, 255]))
            .save(&path)
            .unwrap();

        let result = tool()
            .execute(
                serde_json::json!({"files": [{"path": path.to_string_lossy()}]}),
                &ctx,
            )
            .await;

        assert!(result.content.contains("(image 4×3,"), "{}", result.content);
        let ContentBlock::Image {
            path: snapshot,
            width: Some(4),
            height: Some(3),
        } = &result.images[0]
        else {
            panic!("应产带尺寸的 Image 块: {:?}", result.images);
        };
        assert!(
            std::path::Path::new(snapshot).starts_with(
                sessions_root
                    .path()
                    .join(&ctx.ident.scope_id)
                    .join("images")
            ),
            "{snapshot}"
        );
        assert!(result.tags.is_empty(), "图片不贴 file.seen");
    }
}
