//! apply_patch 工具本体：声明、Tool 与 FsTool 实现、注册入口。
//!
//! 两个实现共用同一次 parse_patch——权限引擎看到的路径就是执行写到的路径。

use std::sync::Arc;

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;

use crate::agent::storage::SharedSnapshots;
use crate::agent::tools::shared::paths::resolve_path;
use crate::agent::tools::{FsTool, Tool, ToolContext, ToolResult, parse_tool_args, schema_for};
use wem_agent_core::agent::runtime::Prompt;
use wem_agent_core::model::vocabulary::Tag;

use super::exec::execute_patch;
use super::patch::{FileOp, parse_patch};

pub(crate) struct ApplyPatch {
    edit_snapshots: Arc<SharedSnapshots>,
    /// 编辑守卫的拒绝措辞从这里取：注册时注入，工具不认识具体文案
    prompt: Arc<dyn Prompt>,
}

impl ApplyPatch {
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
struct ApplyPatchArgs {
    /// The patch text in Codex apply_patch format:
    /// * Begin Patch / * Update File: / * Add File: / * Delete File: / *** End Patch
    patch: String,
}

#[async_trait]
impl Tool for ApplyPatch {
    fn name(&self) -> &str {
        "apply_patch"
    }
    fn description(&self) -> &str {
        "Apply one multi-file patch (add/update/delete files in a single call)"
    }
    fn input_schema(&self) -> serde_json::Value {
        schema_for::<ApplyPatchArgs>()
    }
    fn prompt(&self) -> &str {
        "Apply changes to multiple files in one operation using patch format.\n\
         **Format**:\n\
         ```\n\
         *** Begin Patch\n\
         *** Update File: path/to/file\n\
         context line (with leading workspace)\n\
         -line to remove\n\
         +line to add\n\
         *** Add File: path/to/new/file\n\
         file content here\n\
         *** Delete File: path/to/remove\n\
         *** End Patch\n\
         ```\n\
         **Rules**:\n\
         - One call, many files: put every edit of one change into the same patch. Do not split \
         related edits across separate apply_patch calls.\n\
         - `Update File`: include context lines (unchanged) around changes for precise matching.\n\
         - Context must match uniquely — if ambiguous, add more surrounding lines.\n\
         - Files are applied independently: if one fails, others still succeed.\n\
         - You must `read_file` a file before updating it.\n\
         - Multiple hunks in one file: separate with `@@` on its own line."
    }

    fn summary(&self, _args: &serde_json::Value, result: &ToolResult) -> String {
        // 结果正文首行是「All N file(s) updated successfully.」或错误头
        let first = result.content.lines().next().unwrap_or("(empty)");
        let head = &first[..first.floor_char_boundary(first.len().min(120))];
        if result.is_error() {
            format!("应用补丁失败：{head}")
        } else {
            head.to_string()
        }
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let args: ApplyPatchArgs = match parse_tool_args(args) {
            Ok(a) => a,
            Err(e) => return ToolResult::error(format!("Invalid args: {}", e)),
        };

        let ops = match parse_patch(&args.patch) {
            Ok(o) => o,
            Err(e) => return ToolResult::error(format!("Patch parse error: {}", e)),
        };

        // 路径边界不放工具里：编辑不硬绑工作目录——全局助手要改任意文件夹文件，
        // read_file/write_file 本就按绝对路径可达。越界由权限引擎的路径规则
        // 判定：工具把全部目标路径交给引擎（path_targets），判定与执行
        // 共用同一条路径解析（edit_guard 头注释同此约定）。

        let results = execute_patch(
            &ops,
            self.edit_snapshots.as_ref(),
            self.prompt.as_ref(),
            ctx,
        )
        .await;

        let mut output = String::new();
        let success_count = results.iter().filter(|r| r.success).count();
        let fail_count = results.len() - success_count;
        // 成功落盘的文件各贴一条事实（见 exec）；结果整体标错时也带：它们是真发生了的
        let tags: Vec<Tag> = results.iter().filter_map(|r| r.seen.clone()).collect();

        for r in &results {
            let icon = if r.success { "✅" } else { "❌" };
            output.push_str(&format!("{} {} — {}\n", icon, r.path, r.message));
        }

        if fail_count > 0 {
            output.push_str(&format!(
                "\n{} succeeded, {} failed. Re-read failed files and retry.",
                success_count, fail_count
            ));
            // 有失败就标 error：agent 应重试失败的文件；也计入连续失败保护
            // （否则模型可无限发半失败 patch，MAX_CONSECUTIVE 兜底失效）
            // 计数与「怎么重试」只在 output 尾部说一遍，头里不重复。
            // 头一句按事实说：全失败是 failed，部分成功才是 partially applied
            let head = if success_count == 0 {
                "Patch failed:"
            } else {
                "Patch partially applied:"
            };
            ToolResult::error(format!("{head}\n{output}")).with_tags(tags)
        } else {
            ToolResult::ok(format!(
                "All {} file(s) updated successfully.\n{}",
                success_count, output
            ))
            .with_tags(tags)
        }
    }
}

/// 路径声明：从补丁正文提取全部目标路径（一个补丁可改多个文件）。
/// 与 execute 共用同一个 parse_patch——判定看到的和执行写到的是同一组路径。
impl FsTool for ApplyPatch {
    fn path_targets(
        &self,
        args: &serde_json::Value,
        working_dir: &std::path::Path,
    ) -> Vec<std::path::PathBuf> {
        let Some(patch) = args.get("patch").and_then(|v| v.as_str()) else {
            return Vec::new();
        };
        parse_patch(patch)
            .unwrap_or_default()
            .into_iter()
            .map(|op| {
                let path = match op {
                    FileOp::Update { path, .. }
                    | FileOp::Add { path, .. }
                    | FileOp::Delete { path } => path,
                };
                resolve_path(&path, working_dir)
            })
            .collect()
    }
}

pub(crate) fn register(
    reg: &crate::agent::tools::tool_registry::ToolRegistry,
    edit_snapshots: Arc<SharedSnapshots>,
    prompt: Arc<dyn Prompt>,
) {
    reg.register_fs(ApplyPatch {
        edit_snapshots,
        prompt,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::prompt::DefaultPrompt;
    use crate::agent::tools::builtin::read_file::FileRead;
    use crate::agent::tools::builtin::write_file::FileWrite;
    use crate::agent::tools::file_facts::Seen;
    use crate::agent::tools::file_facts::content_version;
    use crate::tests;
    use wem_agent_core::agent::runtime::PromptText;
    use wem_agent_core::agent::runtime::TaggedMessage;

    fn tool() -> ApplyPatch {
        ApplyPatch::for_test(
            std::sync::Arc::new(crate::agent::storage::SharedSnapshots::in_memory()),
            std::sync::Arc::new(DefaultPrompt),
        )
    }

    /// 真读一次文件，把结果里的事实装进一份新上下文：等价于「那条结果消息已在
    /// 有效上下文里」（生产路径是结果落账、下一步的快照从账取）
    async fn after_reading(
        ctx: &ToolContext,
        sessions_root: &std::path::Path,
        files: serde_json::Value,
    ) -> ToolContext {
        let read = FileRead
            .execute(serde_json::json!({ "files": files }), ctx)
            .await;
        assert!(!read.is_error(), "读应成功: {}", read.content);
        tests::with_facts(
            tests::test_ctx(&ctx.env.working_dir, sessions_root),
            vec![TaggedMessage {
                seq: 0,
                tags: read.tags,
            }],
        )
    }

    /// 守卫走账：从未读过硬拒；读后被外部改过拒（ModifiedSinceRead）；读过当前版
    /// 才按上下文应用，写完贴各 hunk 在新文件里的行区间
    #[tokio::test]
    async fn patch_requires_the_current_version_in_the_account() {
        let tool = tool();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("a.txt");
        std::fs::write(&target, "alpha\nbeta\n").unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = crate::tests::test_ctx(dir.path(), sessions_root.path());
        let patch = "*** Begin Patch\n*** Update File: a.txt\n-alpha\n+ALPHA\n*** End Patch";

        // 从未读过：硬拒——那是「先读后写」纪律本身
        let r = tool
            .execute(serde_json::json!({ "patch": patch }), &ctx)
            .await;
        assert!(r.is_error(), "未读过应拒绝");
        let expected = DefaultPrompt.text(PromptText::FileNotRead);
        assert!(r.content.contains(&expected), "{}", r.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "alpha\nbeta\n");

        // 读过当前版：按上下文应用；贴上的事实是新版本 + hunk 在新文件里的行区间
        let ctx = after_reading(
            &ctx,
            sessions_root.path(),
            serde_json::json!([{ "path": "a.txt" }]),
        )
        .await;
        let r = tool
            .execute(serde_json::json!({ "patch": patch }), &ctx)
            .await;
        assert!(!r.is_error(), "读过应放行: {}", r.content);
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "ALPHA\nbeta\n");
        let seen: Seen = serde_json::from_value(r.tags[0].data.clone()).unwrap();
        assert_eq!(
            seen,
            Seen::ranged(content_version(b"ALPHA\nbeta\n"), vec![[1, 2]]),
            "读过整文件再打补丁：贴回的覆盖仍是整文件（这里是两行的全文区间）"
        );

        // 外部重写（格式化工具的典型效果：文件变了、要改的那几行还在）
        std::fs::write(&target, "alpha\nbeta\ngamma\n").unwrap();

        let r = tool
            .execute(serde_json::json!({ "patch": patch }), &ctx)
            .await;
        assert!(
            r.content
                .contains(&DefaultPrompt.text(PromptText::FileModifiedSinceRead)),
            "读后被外部改过：守卫按版本拒，补丁不再自己刷新指纹: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "alpha\nbeta\ngamma\n"
        );

        let other = dir.path().join("fresh.txt");
        std::fs::write(&other, "x\n").unwrap();
        let patch = "*** Begin Patch\n*** Update File: fresh.txt\n-x\n+y\n*** End Patch";
        let r = tool
            .execute(serde_json::json!({ "patch": patch }), &ctx)
            .await;
        assert!(r.is_error(), "别的文件没读过仍应拒绝");
        assert!(
            r.content
                .contains(&DefaultPrompt.text(PromptText::FileNotRead)),
            "{}",
            r.content
        );
    }

    /// 补丁写完贴的覆盖 = 先前看过的行平移到新版本 ∪ hunk 的新区间：
    /// 读全文 → 补丁 → 接着整文件覆盖允许；只读过一段 → 改读过的那段 → 覆盖 = 那一段 ∪ hunk，
    /// 改动之后的已知段按行数差平移；没读过的行补丁照样拒
    #[tokio::test]
    async fn a_patch_keeps_what_the_model_already_knew() {
        let tool = tool();
        let write = || {
            FileWrite::for_test(
                Arc::new(crate::agent::storage::SharedSnapshots::in_memory()),
                Arc::new(DefaultPrompt),
            )
        };
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("a.txt");
        std::fs::write(&target, "l1\nl2\nl3\nl4\n").unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = crate::tests::test_ctx(dir.path(), sessions_root.path());
        let patch = |body: &str| serde_json::json!({ "patch": format!("*** Begin Patch\n*** Update File: a.txt\n{body}\n*** End Patch") });
        let facts_of = |tags: Vec<Tag>| {
            tests::with_facts(
                tests::test_ctx(dir.path(), sessions_root.path()),
                vec![TaggedMessage { seq: 0, tags }],
            )
        };

        // 读全文 → 补丁改一段：贴回的仍是整文件，接着 write_file 整文件覆盖放行
        let ctx = after_reading(
            &ctx,
            sessions_root.path(),
            serde_json::json!([{ "path": "a.txt" }]),
        )
        .await;
        let r = tool.execute(patch("-l2\n+L2\n+L2b"), &ctx).await;
        assert!(!r.is_error(), "{}", r.content);
        let seen: Seen = serde_json::from_value(r.tags[0].data.clone()).unwrap();
        assert_eq!(
            seen,
            Seen::ranged(content_version(b"l1\nL2\nL2b\nl3\nl4\n"), vec![[1, 5]]),
            "读过全文（四行）再插入一行：平移后并上 hunk，仍是全文"
        );
        let r = write()
            .execute(
                serde_json::json!({"path": "a.txt", "content": "whole\n"}),
                &facts_of(r.tags),
            )
            .await;
        assert!(
            !r.is_error(),
            "补丁之后接着整文件覆盖不必重读: {}",
            r.content
        );

        // 分两次读过 1 与 3-4、把第 1 行换成两行：已知的 3-4 平移成 4-5，并上 hunk 的 1-2
        std::fs::write(&target, "l1\nl2\nl3\nl4\n").unwrap();
        let ctx = after_reading(
            &ctx,
            sessions_root.path(),
            serde_json::json!([
                { "path": "a.txt", "offset": 1, "limit": 1 },
                { "path": "a.txt", "offset": 3, "limit": 2 }
            ]),
        )
        .await;
        let r = tool.execute(patch("-l1\n+L1\n+X"), &ctx).await;
        assert!(!r.is_error(), "{}", r.content);
        let seen: Seen = serde_json::from_value(r.tags[0].data.clone()).unwrap();
        assert_eq!(
            seen,
            Seen::ranged(
                content_version(b"L1\nX\nl2\nl3\nl4\n"),
                vec![[1, 2], [4, 5]]
            ),
            "同版本两段读合并成覆盖；改动之后的 3-4 按行数差平移成 4-5"
        );

        // 只读过 1-2、把第 2 行换成两行：覆盖 = 1-2 平移（1）∪ hunk 2-3 = 1-3；
        // 第 4 行（现在是第 5 行）没读过，再补它要拒
        std::fs::write(&target, "l1\nl2\nl3\nl4\n").unwrap();
        let ctx = after_reading(
            &ctx,
            sessions_root.path(),
            serde_json::json!([{ "path": "a.txt", "offset": 1, "limit": 2 }]),
        )
        .await;
        let r = tool.execute(patch("-l2\n+L2\n+L2b"), &ctx).await;
        assert!(!r.is_error(), "{}", r.content);
        let seen: Seen = serde_json::from_value(r.tags[0].data.clone()).unwrap();
        assert_eq!(seen.ranges, Some(vec![[1, 3]]), "那一段 ∪ hunk");
        let r = tool.execute(patch("-l4\n+L4"), &facts_of(r.tags)).await;
        assert!(r.is_error(), "没读过的行补丁照样拒");
        assert!(r.content.contains("5-5"), "{}", r.content);
    }

    /// 只读过一段、改另一段：RangeUnseen，点名要补读的区间，文件不动
    #[tokio::test]
    async fn patching_lines_that_were_not_read_is_refused() {
        let tool = tool();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        std::fs::write(dir.path().join("a.txt"), "l1\nl2\nl3\nl4\n").unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = crate::tests::test_ctx(dir.path(), sessions_root.path());
        let ctx = after_reading(
            &ctx,
            sessions_root.path(),
            serde_json::json!([{ "path": "a.txt", "offset": 1, "limit": 2 }]),
        )
        .await;

        let patch = "*** Begin Patch\n*** Update File: a.txt\n-l4\n+L4\n*** End Patch";
        let r = tool
            .execute(serde_json::json!({ "patch": patch }), &ctx)
            .await;
        assert!(r.is_error(), "没读过的行不许改");
        assert!(r.content.contains("4-4"), "要点名要补读的行: {}", r.content);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "l1\nl2\nl3\nl4\n"
        );

        // 读过 1-2、要改 2-3：差 3-3
        let patch = "*** Begin Patch\n*** Update File: a.txt\n l2\n-l3\n+L3\n*** End Patch";
        let r = tool
            .execute(serde_json::json!({ "patch": patch }), &ctx)
            .await;
        assert!(r.is_error(), "上下文跨到没读过的行也不许改");
        assert!(r.content.contains("3-3"), "{}", r.content);
    }

    /// 删除与编辑同一纪律：没读过拒绝删除（原样保留）；整份读过放行，
    /// 删除成功的事实进账（exists:false），同路径重建后按没看过处理
    #[tokio::test]
    async fn delete_requires_read_and_records_the_deletion() {
        let tool = tool();
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("old.txt");
        std::fs::write(&target, "bye\n").unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = crate::tests::test_ctx(dir.path(), sessions_root.path());
        let patch = "*** Begin Patch\n*** Delete File: old.txt\n*** End Patch";

        // 没读过：拒绝删除，文件原样保留
        let r = tool
            .execute(serde_json::json!({ "patch": patch }), &ctx)
            .await;
        assert!(r.is_error(), "未读过应拒绝删除");
        let expected = DefaultPrompt.text(PromptText::FileNotRead);
        assert!(r.content.contains(&expected), "{}", r.content);
        assert!(target.exists(), "被拒的删除不得动文件");

        // 读过 → 删除成功，贴 exists:false
        let ctx = after_reading(
            &ctx,
            sessions_root.path(),
            serde_json::json!([{ "path": "old.txt" }]),
        )
        .await;
        let r = tool
            .execute(serde_json::json!({ "patch": patch }), &ctx)
            .await;
        assert!(!r.is_error(), "读过应放行: {}", r.content);
        assert!(!target.exists());
        let seen: Seen = serde_json::from_value(r.tags[0].data.clone()).unwrap();
        assert_eq!(seen, Seen::deleted());

        // 删过的事实进账后同路径重建：按没看过处理，不能拿旧版本误放行
        std::fs::write(&target, "reborn\n").unwrap();
        let ctx = tests::with_facts(
            tests::test_ctx(dir.path(), sessions_root.path()),
            vec![TaggedMessage {
                seq: 0,
                tags: r.tags.clone(),
            }],
        );
        let r = tool
            .execute(serde_json::json!({ "patch": patch }), &ctx)
            .await;
        assert!(r.is_error(), "重建的文件没看过");
        assert!(
            r.content
                .contains(&DefaultPrompt.text(PromptText::FileNotRead)),
            "{}",
            r.content
        );
        assert!(target.exists());
    }

    /// 成功的摘要取结果首行本身；把截断后的字节偏移写成摘要会让界面显示一个数字
    #[test]
    fn summary_shows_the_first_line_of_the_result() {
        let tool = tool();
        let ok =
            ToolResult::ok("All 1 file(s) updated successfully.\n✅ a.txt — Applied 1 hunk(s)");
        assert_eq!(
            tool.summary(&serde_json::json!({}), &ok),
            "All 1 file(s) updated successfully."
        );
        let failed = ToolResult::error("Patch failed:\n❌ a.txt — Hunk 1 failed");
        assert_eq!(
            tool.summary(&serde_json::json!({}), &failed),
            "应用补丁失败：Patch failed:"
        );
    }
}
