//! 编辑类工具（apply_patch / write_file）共用的守卫与回显。
//!
//! 两件事只此一份，不留给第三份实现的机会：
//! - 编辑前校验：文件已存在时须「本 agent 读过且内容指纹一致」，否则拒绝
//!   （防覆盖用户手改；write_file 也没有绕过守卫的例外）
//! - 落盘后回带行级 diff（模型与 UI 都能看到确切改了什么）
//!
//! 拒绝的措辞从文案组件取（prompt 参数）：工具不认识具体文案，注册时注入哪套就用哪套。
//!
//! 路径边界不在这里：编辑不硬绑工作目录（全局助手要改任意文件夹文件），
//! 越界的第一道在调用方入口（contained_path，词法判定）；
//! 这里是第二道安全网——工具把目标路径交给权限引擎
//!（各工具的 path_targets），判定与执行共用同一条路径解析。

use std::path::Path;

use crate::agent::prompt::AssemblyPrompt;
use crate::agent::storage::file_tracker::{ReadTracker, VerifyError, content_hash};
use wem_agent_core::agent::tools::ToolContext;

/// 编辑前校验：文件已存在时必须「本 agent 读过且内容指纹一致」——未读过或
/// 被外部改过一律拒绝并要求先 read_file；文件不存在（新建）直接放行。
pub(crate) async fn verify_before_edit(
    tracker: &dyn ReadTracker,
    ctx: &ToolContext,
    path: &Path,
    prompt: &dyn AssemblyPrompt,
) -> Result<(), String> {
    let Ok(meta) = tokio::fs::metadata(path).await else {
        return Ok(()); // 新建：无既有内容可覆盖，无需先读
    };
    // 读一次内容算指纹：时间戳变了但内容没变时不该拦（编辑器重写、checkout、
    // 格式化工具原样回写都会刷新 mtime）
    let Ok(bytes) = tokio::fs::read(path).await else {
        return Ok(());
    };
    tracker
        .verify(
            &ctx.ident.agent_id,
            path,
            &ctx.env.working_dir,
            meta.len(),
            content_hash(&bytes),
        )
        .map_err(|err| match err {
            VerifyError::NotRead => prompt.file_not_read(),
            VerifyError::Modified { recorded, current } => {
                prompt.file_modified_since_read(recorded, current)
            }
        })
}

/// apply_patch 的守卫：只有「从未读过」才拒。内容变了（格式化工具重写、
/// 别的 agent 动过）只刷新指纹后放行——补丁按上下文匹配，上下文对不上它
/// 自己会失败；一律拒绝只是纯摩擦（实测这条占补丁失败的大头）。
/// 返回 true = 刷新过指纹，调用方在结果里提一句，让模型知道文件被别人动过
pub(crate) async fn refresh_for_patch(
    tracker: &dyn ReadTracker,
    ctx: &ToolContext,
    path: &Path,
    prompt: &dyn AssemblyPrompt,
) -> Result<bool, String> {
    let Ok(meta) = tokio::fs::metadata(path).await else {
        return Ok(false); // 新建：无既有内容可覆盖
    };
    let Ok(bytes) = tokio::fs::read(path).await else {
        return Ok(false);
    };
    let hash = content_hash(&bytes);
    match tracker.verify(
        &ctx.ident.agent_id,
        path,
        &ctx.env.working_dir,
        meta.len(),
        hash,
    ) {
        Ok(()) => Ok(false),
        Err(VerifyError::Modified { .. }) => {
            tracker.touch(
                &ctx.ident.agent_id,
                path,
                &ctx.env.working_dir,
                meta.len(),
                hash,
            );
            Ok(true)
        }
        Err(err) => Err(match err {
            VerifyError::NotRead => prompt.file_not_read(),
            VerifyError::Modified { recorded, current } => {
                prompt.file_modified_since_read(recorded, current)
            }
        }),
    }
}

/// 落盘后记录内容指纹（agent 知道文件当前状态，后续编辑不误报「被外部改过」）
pub(crate) async fn touch_after_edit(tracker: &dyn ReadTracker, ctx: &ToolContext, path: &Path) {
    if let Ok(meta) = tokio::fs::metadata(path).await
        && let Ok(bytes) = tokio::fs::read(path).await
    {
        tracker.touch(
            &ctx.ident.agent_id,
            path,
            &ctx.env.working_dir,
            meta.len(),
            content_hash(&bytes),
        );
    }
}

/// 删除成功后清掉追踪条目——留下的指纹描述的是已不存在的文件。
/// 与 touch_after_edit 成对：写完记状态、删完忘状态
pub(crate) fn forget_after_delete(tracker: &dyn ReadTracker, ctx: &ToolContext, path: &Path) {
    tracker.clear(&ctx.ident.agent_id, path, &ctx.env.working_dir);
}

/// 计算行级 unified diff（git 风格：@@ hunk 头 + 行号，含上下文与统计）。
///
/// 输出格式：
///   +N −M                          （统计行）
///   @@ -start,len +start,len @@    （hunk 头，3 行上下文）
///      行号  内容                  （上下文行）
///   -行号  内容                    （删除行）
///   +行号  内容                    （新增行）
///
/// 行号来自 similar 的 old_index/new_index（1-based），
/// 供模型引用「改的是第几行」，也让 UI 渲染更清晰。
pub(crate) fn compute_diff(old: &str, new: &str) -> String {
    use similar::{ChangeTag, TextDiff};
    let diff = TextDiff::from_lines(old, new);
    let mut added = 0u32;
    let mut deleted = 0u32;

    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => deleted += 1,
            ChangeTag::Equal => {}
        }
    }

    let mut out = String::new();
    out.push_str(&format!("+{} −{}", added, deleted));

    // 按 grouped_ops 分 hunk（3 行上下文），每 hunk 输出 git 风格 @@ 头 + 带行号的行
    for group in diff.grouped_ops(3) {
        // grouped_ops 的每组至少含一个 op（similar 的约定），首尾取用必存在
        let first_old = group[0].old_range();
        let first_new = group[0].new_range();
        let last = group.last().expect("grouped_ops 每组至少一个 op");
        let old_start = first_old.start + 1;
        let new_start = first_new.start + 1;
        let old_len = last.old_range().end - first_old.start;
        let new_len = last.new_range().end - first_new.start;
        out.push_str(&format!(
            "\n@@ -{old_start},{old_len} +{new_start},{new_len} @@"
        ));
        for op in &group {
            for change in diff.iter_changes(op) {
                // 前缀 + 行号（删除行用旧行号、新增行用新行号、上下文行任取）
                let (prefix, lineno) = match change.tag() {
                    ChangeTag::Insert => ('+', change.new_index().map(|i| i + 1).unwrap_or(0)),
                    ChangeTag::Delete => ('-', change.old_index().map(|i| i + 1).unwrap_or(0)),
                    ChangeTag::Equal => (' ', change.old_index().map(|i| i + 1).unwrap_or(0)),
                };
                out.push_str(&format!(
                    "\n{prefix}{lineno:>4} {}",
                    change.value().trim_end()
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diff_reports_stats_and_lines() {
        let d = compute_diff("a\nb\nc\n", "a\nB\nc\n");
        assert!(d.starts_with("+1 −1"), "统计行在前: {d}");
        assert!(d.contains("-   2 b"), "删除行带旧行号");
        assert!(d.contains("+   2 B"), "新增行带新行号");
        assert!(d.contains("@@"));
    }
}
