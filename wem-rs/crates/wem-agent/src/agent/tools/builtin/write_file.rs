//! write_file — 整文件覆盖；走与 apply_patch 同一套编辑守卫（查账里的 file.seen）。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::agent::storage::{SharedSnapshots, write_atomic};
use crate::agent::tools::file_facts::{Seen, content_version};
use crate::agent::tools::paths::resolve_path;
use crate::agent::tools::shared::edit_guard;
use crate::agent::tools::{FsTool, Tool, ToolContext, ToolResult, parse_tool_args, schema_for};
use wem_agent_core::agent::runtime::Prompt;
use wem_agent_core::model::vocabulary::FILE_SEEN;

pub(crate) fn register(
    reg: &crate::agent::tools::tool_registry::ToolRegistry,
    edit_snapshots: Arc<SharedSnapshots>,
    prompt: Arc<dyn Prompt>,
) {
    reg.register_fs(FileWrite {
        edit_snapshots,
        prompt,
    });
}

// ─── FileWrite ─────────────────────────────────────────────────

pub(crate) struct FileWrite {
    edit_snapshots: Arc<SharedSnapshots>,
    /// 编辑守卫的拒绝措辞从这里取：注册时注入，工具不认识具体文案
    prompt: Arc<dyn Prompt>,
}

impl FileWrite {
    /// 别处的测试直接驱动工具本体时用（不经注册入口）
    #[cfg(test)]
    pub(crate) fn for_test(edit_snapshots: Arc<SharedSnapshots>, prompt: Arc<dyn Prompt>) -> Self {
        Self {
            edit_snapshots,
            prompt,
        }
    }
}

#[derive(Deserialize, JsonSchema)]
struct FileWriteArgs {
    /// File path (relative to working dir, or absolute)
    path: String,
    content: String,
}

#[async_trait]
impl Tool for FileWrite {
    fn aliases(&self) -> &'static [&'static str] {
        &["filewrite", "write", "createfile", "savefile"]
    }

    fn name(&self) -> &str {
        "write_file"
    }
    fn description(&self) -> &str {
        "Write content to a file (creates or overwrites)"
    }
    fn input_schema(&self) -> serde_json::Value {
        schema_for::<FileWriteArgs>()
    }
    fn prompt(&self) -> &str {
        "Write content to a file (creates or overwrites).\n\
         **When to use**: Creating new files or doing a full rewrite.\n\
         **Tips**:\n\
         - Creates parent directories automatically.\n\
         - **Overwrites** existing files — for partial edits, prefer `apply_patch`.\n\
         - Overwriting an existing file requires having read the whole of it (read_file \
           without a partial range, and unchanged since); the guard checks what is in your \
           context, not what a tool remembers.\n\
         - For large files with small changes, use `apply_patch` instead."
    }

    fn summary(&self, args: &serde_json::Value, result: &ToolResult) -> String {
        let path = args.get("path").and_then(|v| v.as_str()).unwrap_or("?");
        if result.is_error() {
            format!("写入 {path} 失败")
        } else {
            format!("写入 {path}")
        }
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let args: FileWriteArgs = match parse_tool_args(args) {
            Ok(a) => a,
            Err(e) => return ToolResult::error(format!("Invalid args: {}", e)),
        };
        let path = resolve_path(&args.path, &ctx.env.working_dir);

        // 既有文件的当前字节：守卫按它算版本、diff 按它出旧文。读不到（新建）就没有
        // 既有内容可覆盖，守卫不问
        let bytes = tokio::fs::read(&path).await.ok();
        // 原文读出供 diff 回显。存在与否单独取：读不成文本（二进制旧内容）的既有文件
        // 也走覆盖写，报成「新建」会让模型以为覆盖没有发生
        let existed = tokio::fs::try_exists(&path).await.unwrap_or(false);
        let original = bytes
            .as_deref()
            .and_then(|bytes| std::str::from_utf8(bytes).ok().map(str::to_owned));
        if let Some(bytes) = bytes.as_deref() {
            // 编辑守卫（与 apply_patch 共用同一套）：有效上下文里看过的是磁盘上这一版，
            // 且整份都看过（只读过一段的整文件覆盖会抹掉没看过的部分）
            let coverage = match edit_guard::coverage(ctx, &path, bytes, self.prompt.as_ref()) {
                Ok(coverage) => coverage,
                Err(message) => return ToolResult::error(message),
            };
            let lines = edit_guard::line_count(bytes);
            let required: Vec<[usize; 2]> =
                (lines > 0).then(|| vec![[1, lines]]).unwrap_or_default();
            if let Err(message) = edit_guard::require(&coverage, &required, self.prompt.as_ref()) {
                return ToolResult::error(message);
            }
        }
        // 落盘前存快照（撤销的数据层；本轮首编辑开点、同文件一次）
        let scope = ctx.ident.scope_id.as_str();
        let agent = ctx.ident.agent_id.as_str();
        let _ = self.edit_snapshots.open_point(scope, agent);
        let _ = self.edit_snapshots.save_file(scope, agent, &path);

        match write_atomic(&path, args.content.as_bytes()) {
            Ok(()) => {
                // 写结果本身就是证据：整份新内容贴成 file.seen，下一次守卫按它判
                let seen = Seen::whole(content_version(args.content.as_bytes())).tag(
                    FILE_SEEN,
                    &path,
                    &ctx.env.working_dir,
                );
                // 覆盖写回带 diff（模型自查改了什么，与 apply_patch 同款回显）
                let body = match (&original, existed) {
                    (Some(old), _) if old != &args.content => format!(
                        "Written {} bytes to {}:\n{}",
                        args.content.len(),
                        path.display(),
                        edit_guard::compute_diff(old, &args.content),
                    ),
                    (Some(_), _) => format!(
                        "Written {} bytes to {} (content unchanged)",
                        args.content.len(),
                        path.display()
                    ),
                    (None, true) => format!(
                        "Written {} bytes to {} (previous content was not text; no diff)",
                        args.content.len(),
                        path.display()
                    ),
                    (None, false) => format!(
                        "Written {} bytes to {} (new file)",
                        args.content.len(),
                        path.display()
                    ),
                };
                ToolResult::ok(body).with_tags(vec![seen])
            }
            Err(e) => ToolResult::soft_error(format!("Failed to write {}: {}", path.display(), e)),
        }
    }
}

impl FsTool for FileWrite {
    fn path_targets(&self, args: &serde_json::Value, working_dir: &Path) -> Vec<PathBuf> {
        extract_path(args)
            .map(|p| vec![resolve_path(&p, working_dir)])
            .unwrap_or_default()
    }
}

/// 从 args 提取 path 字段（权限检查在 execute 前，避免完整反序列化）
fn extract_path(args: &serde_json::Value) -> Option<String> {
    args.get("path").and_then(|v| v.as_str()).map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::prompt::DefaultPrompt;
    use crate::agent::tools::builtin::read_file::FileRead;
    use crate::tests;
    use wem_agent_core::agent::runtime::PromptText;
    use wem_agent_core::agent::runtime::TaggedMessage;

    fn write_tool() -> FileWrite {
        FileWrite::for_test(
            Arc::new(SharedSnapshots::in_memory()),
            Arc::new(DefaultPrompt),
        )
    }

    /// 真读一次文件，把结果里的事实装进一份新上下文：等价于「那条结果消息已在
    /// 有效上下文里」（生产路径是结果落账、下一步的快照从账取）
    async fn after_reading(
        ctx: &ToolContext,
        sessions_root: &Path,
        files: serde_json::Value,
    ) -> ToolContext {
        let read = FileRead
            .execute(serde_json::json!({ "files": files }), ctx)
            .await;
        assert!(!read.is_error(), "读应成功: {}", read.content);
        assert!(!read.tags.is_empty(), "读完成功要贴事实");
        tests::with_facts(
            tests::test_ctx(&ctx.env.working_dir, sessions_root),
            vec![TaggedMessage {
                seq: 0,
                tags: read.tags,
            }],
        )
    }

    /// 整文件覆盖的守卫走账：没读过拒；整份读过放行且回带 diff，写完贴整文件的事实；
    /// 只读过一段拒（RangeUnseen）；外部改过拒（ModifiedSinceRead）；新建直接放行
    #[tokio::test]
    async fn overwrite_guard_reads_the_account() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("a.txt");
        std::fs::write(&target, "old\nline 2\n").unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = tests::test_ctx(dir.path(), sessions_root.path());
        let tool = write_tool();
        let overwrite = serde_json::json!({"path": "a.txt", "content": "new\nline 2\n"});

        // 没读过：拒绝，提示先读
        let r = tool.execute(overwrite.clone(), &ctx).await;
        assert!(r.is_error(), "未读过应拒绝");
        let expected = DefaultPrompt.text(PromptText::FileNotRead);
        assert!(r.content.contains(&expected), "{}", r.content);

        // 只读过一段：版本对得上，但整文件覆盖会抹掉没看过的第二行
        let ctx = after_reading(
            &ctx,
            sessions_root.path(),
            serde_json::json!([{ "path": "a.txt", "offset": 1, "limit": 1 }]),
        )
        .await;
        let r = tool.execute(overwrite.clone(), &ctx).await;
        assert!(r.is_error(), "只读一段不能整文件覆盖");
        assert!(r.content.contains("2-2"), "要点名没读过的行: {}", r.content);
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "old\nline 2\n",
            "被拒的写不许动文件"
        );

        // 整份读过 → 覆盖成功、回带 diff、贴整文件的事实
        let ctx = after_reading(
            &ctx,
            sessions_root.path(),
            serde_json::json!([{ "path": "a.txt" }]),
        )
        .await;
        let r = tool.execute(overwrite.clone(), &ctx).await;
        assert!(!r.is_error(), "整份读过应放行: {}", r.content);
        assert!(r.content.contains("+1 −1"), "回带 diff: {}", r.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new\nline 2\n");
        assert_eq!(r.tags.len(), 1);
        assert_eq!(r.tags[0].kind, FILE_SEEN);
        let seen: Seen = serde_json::from_value(r.tags[0].data.clone()).unwrap();
        assert_eq!(seen, Seen::whole(content_version(b"new\nline 2\n")));

        // 刚写完的事实进账，接着再写不必重读
        let ctx = tests::with_facts(
            tests::test_ctx(dir.path(), sessions_root.path()),
            vec![TaggedMessage {
                seq: 0,
                tags: r.tags.clone(),
            }],
        );
        let r = tool
            .execute(
                serde_json::json!({"path": "a.txt", "content": "again\nline 2\n"}),
                &ctx,
            )
            .await;
        assert!(!r.is_error(), "自己写过的文件自己知道: {}", r.content);

        // 外部改过：版本对不上，拒
        std::fs::write(&target, "edited elsewhere\n").unwrap();
        let r = tool.execute(overwrite, &ctx).await;
        assert!(r.is_error(), "外部改过应拒绝");
        assert!(
            r.content
                .contains(&DefaultPrompt.text(PromptText::FileModifiedSinceRead)),
            "{}",
            r.content
        );

        // 新建文件：无需先读，直接放行
        let r = tool
            .execute(serde_json::json!({"path": "b.txt", "content": "x"}), &ctx)
            .await;
        assert!(!r.is_error());
        assert!(r.content.contains("new file"), "{}", r.content);
    }

    /// 覆盖一个非文本的既有文件：不给 diff，但也不能报成「新建」——那会让
    /// 模型以为这次调用没有覆盖任何东西。旧历史里的整文件事实仍能放行
    #[tokio::test]
    async fn overwriting_a_binary_file_is_not_reported_as_a_new_file() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("blob.png");
        let raw = [0xff, 0xfe, 0x00];
        std::fs::write(&target, raw).unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let tool = write_tool();
        let fact = Seen::whole(content_version(&raw)).tag(FILE_SEEN, &target, dir.path());
        let ctx = tests::with_facts(
            tests::test_ctx(dir.path(), sessions_root.path()),
            vec![TaggedMessage {
                seq: 0,
                tags: vec![fact],
            }],
        );
        let r = tool
            .execute(
                serde_json::json!({"path": "blob.png", "content": "text now"}),
                &ctx,
            )
            .await;

        assert!(!r.is_error(), "{}", r.content);
        assert!(
            r.content.contains("previous content was not text"),
            "{}",
            r.content
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "text now");
    }
}
