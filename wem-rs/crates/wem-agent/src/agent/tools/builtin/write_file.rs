//! write_file — 整文件覆盖；走与 apply_patch 同一套编辑守卫。

use std::path::{Path, PathBuf};

use std::sync::Arc;

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::agent::prompt::AssemblyPrompt;
use crate::agent::storage::edit_snapshot::EditSnapshotStore;
use crate::agent::storage::file_tracker::ReadTrackerHandle;
use crate::agent::tools::paths::{extract_path, resolve_path};
use crate::agent::tools::{FsTool, Tool, ToolContext, ToolResult, parse_tool_args, schema_for};

pub(crate) fn register(
    reg: &crate::agent::tools::registry::ToolRegistry,
    file_tracker: ReadTrackerHandle,
    edit_snapshots: Arc<dyn EditSnapshotStore>,
    prompt: Arc<dyn AssemblyPrompt>,
) {
    reg.register_fs(FileWrite {
        file_tracker,
        edit_snapshots,
        prompt,
    });
}

// ─── FileWrite ─────────────────────────────────────────────────

pub(crate) struct FileWrite {
    file_tracker: ReadTrackerHandle,
    edit_snapshots: Arc<dyn EditSnapshotStore>,
    /// 编辑守卫的拒绝措辞从这里取：注册时注入，工具不认识具体文案
    prompt: Arc<dyn AssemblyPrompt>,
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
         - Overwriting an existing file requires reading it first (read_file); \
           the same read-before-write guard as apply_patch applies.\n\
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

        // 编辑守卫（与 apply_patch 共用同一套）：既有文件须本会话读过且未被外部改动
        if let Err(msg) = crate::agent::tools::shared::edit_guard::verify_before_edit(
            self.file_tracker.as_ref(),
            ctx,
            &path,
            self.prompt.as_ref(),
        )
        .await
        {
            return ToolResult::error(msg);
        }
        // 落盘前存快照（撤销的数据层；本轮首编辑开点、同文件一次）
        let scope = ctx.ident.scope_id.as_str();
        let agent = ctx.ident.agent_id.as_str();
        let _ = self.edit_snapshots.open_point(scope, agent);
        let _ = self.edit_snapshots.save_file(scope, agent, &path);
        // 原文读出供 diff 回显。存在与否单独取：读不成文本（二进制旧内容）的既有文件
        // 也走覆盖写，报成「新建」会让模型以为覆盖没有发生
        let existed = tokio::fs::try_exists(&path).await.unwrap_or(false);
        let original = tokio::fs::read_to_string(&path).await.ok();

        // 与 fs.write 共用同一个原子写：临时文件 + rename，落盘不会出现半截文件；
        // 父目录也由它建，建目录与写文件是同一步
        match crate::agent::tools::shared::atomic_write(&path, args.content.as_bytes()) {
            Ok(()) => {
                crate::agent::tools::shared::edit_guard::touch_after_edit(
                    self.file_tracker.as_ref(),
                    ctx,
                    &path,
                )
                .await;
                // 覆盖写回带 diff（模型自查改了什么，与 apply_patch 同款回显）
                let body = match (&original, existed) {
                    (Some(old), _) if old != &args.content => format!(
                        "Written {} bytes to {}:\n{}",
                        args.content.len(),
                        path.display(),
                        crate::agent::tools::shared::edit_guard::compute_diff(old, &args.content),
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
                ToolResult::ok(body)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::prompt::DefaultPrompt;

    /// write_file 守卫：未读过的既有文件被拒；读过（touch）后放行且回带 diff；
    /// 新建文件直接放行
    #[tokio::test]
    async fn write_guard_requires_read_and_returns_diff() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("a.txt");
        std::fs::write(&target, "old\n").unwrap();

        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = crate::tests::test_ctx(dir.path(), sessions_root.path());

        // 未读过：拒绝，提示先读
        let tool = FileWrite {
            file_tracker: std::sync::Arc::new(crate::agent::storage::FileReadTracker::new()),
            edit_snapshots: std::sync::Arc::new(crate::agent::storage::SharedSnapshots::in_memory()),
            prompt: std::sync::Arc::new(DefaultPrompt),
        };
        let r = tool
            .execute(
                serde_json::json!({"path": "a.txt", "content": "new\n"}),
                &ctx,
            )
            .await;
        assert!(r.is_error(), "未读过应拒绝");
        // 文案归产品（AssemblyPrompt）：断言比对上下文里那份 prompt 的输出，不钉英文字面量
        let expected = DefaultPrompt.file_not_read();
        assert!(r.content.contains(&expected), "{}", r.content);

        // 标记读过 → 覆盖成功且回带 diff
        let meta = std::fs::metadata(&target).unwrap();
        let hash =
            crate::agent::storage::file_tracker::content_hash(&std::fs::read(&target).unwrap());
        tool.file_tracker
            .touch("main", &target, &ctx.env.working_dir, meta.len(), hash);
        let r = tool
            .execute(
                serde_json::json!({"path": "a.txt", "content": "new\n"}),
                &ctx,
            )
            .await;
        assert!(!r.is_error(), "读过应放行: {}", r.content);
        assert!(r.content.contains("+1 −1"), "回带 diff: {}", r.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new\n");

        // 新建文件：无需先读，直接放行
        let r = tool
            .execute(serde_json::json!({"path": "b.txt", "content": "x"}), &ctx)
            .await;
        assert!(!r.is_error());
        assert!(r.content.contains("new file"), "{}", r.content);
    }

    /// 覆盖一个非文本的既有文件：不给 diff，但也不能报成「新建」——
    /// 那会让模型以为这次调用没有覆盖任何东西
    #[tokio::test]
    async fn overwriting_a_binary_file_is_not_reported_as_a_new_file() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("blob.bin");
        std::fs::write(&target, [0xff, 0xfe, 0x00]).unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = crate::tests::test_ctx(dir.path(), sessions_root.path());
        let tool = FileWrite {
            file_tracker: std::sync::Arc::new(crate::agent::storage::FileReadTracker::new()),
            edit_snapshots: std::sync::Arc::new(crate::agent::storage::SharedSnapshots::in_memory()),
            prompt: std::sync::Arc::new(DefaultPrompt),
        };
        let bytes = std::fs::read(&target).unwrap();
        tool.file_tracker.touch(
            "main",
            &target,
            &ctx.env.working_dir,
            bytes.len() as u64,
            crate::agent::storage::file_tracker::content_hash(&bytes),
        );

        let r = tool
            .execute(
                serde_json::json!({"path": "blob.bin", "content": "text now"}),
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
