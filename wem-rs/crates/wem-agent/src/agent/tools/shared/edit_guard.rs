//! 编辑类工具（apply_patch / write_file）共用的守卫与回显。
//!
//! 守卫只查账：模型看过什么，只来自有效上下文里带着 file.seen 标签的消息
//!（约定在 file_facts）。工具不另记一张表——写完贴的标签就是下一次守卫的依据。
//!
//! 判据：取最新一条 file.seen 定版本；同一版本的所有条目合并出行区间覆盖；
//! exists:false（删过）视作没看过。
//! - write_file（与删文件）：版本一致，且覆盖含全文（ranges 为 null，或并集含全文的行）
//! - apply_patch：版本一致，且每个 hunk 的行区间落在覆盖内
//! 拒绝三种：NotRead / ModifiedSinceRead / RangeUnseen。措辞经 Prompt：
//! 工具不认识具体文案，注册时注入哪套就用哪套。
//!
//! 路径边界不在这里：编辑不硬绑工作目录（全局助手要改任意文件夹文件），
//! 越界的第一道在调用方入口（contained_path，词法判定）；
//! 这里是第二道安全网——工具把目标路径交给权限引擎
//!（各工具的 path_targets），判定与执行共用同一条路径解析。

use std::path::Path;

use wem_agent_core::agent::runtime::{Prompt, PromptText};

use crate::agent::tools::shared::file_facts::{Seen, content_version, path_key};
use wem_agent_core::agent::tools::ToolContext;
use wem_agent_core::model::vocabulary::FILE_SEEN;

/// 有效上下文对某个文件的覆盖：整文件（None）或几段行区间（已合并）
#[derive(Debug)]
pub(crate) struct Coverage {
    ranges: Option<Vec<[usize; 2]>>,
}

impl Coverage {
    /// 看过的行区间（None = 整文件）。补丁写完后要把这份覆盖平移到新版本再贴回去
    pub(crate) fn ranges(&self) -> Option<&[[usize; 2]]> {
        self.ranges.as_deref()
    }
}

/// 查账：这个文件在有效上下文里被看过没有、看的是不是磁盘上这一版。
/// bytes 是文件当前的全部字节；文件不存在时调用方不必问（没有既有内容可覆盖）
pub(crate) fn coverage(
    ctx: &ToolContext,
    path: &Path,
    bytes: &[u8],
    prompt: &dyn Prompt,
) -> Result<Coverage, String> {
    let hits: Vec<(u64, Seen)> = ctx
        .context
        .find(FILE_SEEN, Some(&path_key(path, &ctx.env.working_dir)))
        .filter_map(
            |(seq, tag)| match serde_json::from_value::<Seen>(tag.data.clone()) {
                Ok(seen) => Some((seq, seen)),
                Err(error) => {
                    tracing::warn!(
                        kind = %tag.kind,
                        key = %tag.key,
                        %error,
                        "file.seen 标签的 data 读不出来，按没有这一条处理"
                    );
                    None
                }
            },
        )
        .collect();
    // 最新一条定版本：更早的条目描述的是更早的文件状态
    let Some((_, latest)) = hits.iter().max_by_key(|(seq, _)| *seq) else {
        return Err(prompt.text(PromptText::FileNotRead));
    };
    if !latest.exists {
        // 删过：留下的版本描述的是已经不存在的文件，同路径重建后按没看过处理
        return Err(prompt.text(PromptText::FileNotRead));
    }
    let version = content_version(bytes);
    if latest.version != version {
        return Err(prompt.text(PromptText::FileModifiedSinceRead));
    }
    // 同一版本的条目合并：分几次读完一个文件，每段各是一条
    let mut merged: Vec<[usize; 2]> = Vec::new();
    let mut whole = false;
    for (_, seen) in &hits {
        if seen.version != version || !seen.exists {
            continue;
        }
        match &seen.ranges {
            None => whole = true,
            Some(ranges) => merged.extend(ranges.iter().copied()),
        }
    }
    Ok(Coverage {
        ranges: (!whole).then(|| merge(&mut merged)),
    })
}

/// 覆盖够不够：required 的每一段都要落在覆盖里，差的那几段回报给模型补读。
/// 整文件覆盖恒够
pub(crate) fn require(
    coverage: &Coverage,
    required: &[[usize; 2]],
    prompt: &dyn Prompt,
) -> Result<(), String> {
    let Some(covered) = &coverage.ranges else {
        return Ok(());
    };
    let missing = uncovered(required, covered);
    if missing.is_empty() {
        Ok(())
    } else {
        Err(prompt.text(PromptText::FileRangeUnseen { ranges: &missing }))
    }
}

/// required 里没被覆盖的那几段（covered 已排序合并）：读过 1-2、要改 1-3，差 3-3
fn uncovered(required: &[[usize; 2]], covered: &[[usize; 2]]) -> Vec<(usize, usize)> {
    let mut missing = Vec::new();
    for &[start, end] in required {
        let mut cursor = start;
        for &[from, to] in covered {
            if to < cursor {
                continue;
            }
            if from > end {
                break;
            }
            if from > cursor {
                missing.push((cursor, from - 1));
            }
            cursor = cursor.max(to.saturating_add(1));
            if cursor > end {
                break;
            }
        }
        if cursor <= end {
            missing.push((cursor, end));
        }
    }
    missing
}

/// 文件的行数（与 str::lines 同口径；不是 UTF-8 时没有行可言）
pub(crate) fn line_count(bytes: &[u8]) -> usize {
    std::str::from_utf8(bytes).map_or(0, |text| text.lines().count())
}

/// 区间排序并合并相交与相邻的段：读过 1-10 与 11-20 就是读过 1-20
pub(crate) fn merge(ranges: &mut [[usize; 2]]) -> Vec<[usize; 2]> {
    ranges.sort_unstable();
    let mut merged: Vec<[usize; 2]> = Vec::with_capacity(ranges.len());
    for &[start, end] in ranges.iter() {
        match merged.last_mut() {
            Some(last) if start <= last[1].saturating_add(1) => last[1] = last[1].max(end),
            _ => merged.push([start, end]),
        }
    }
    merged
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
/// 带行号是为了让模型能引用「改的是第几行」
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
    use crate::agent::prompt::DefaultPrompt;
    use crate::agent::tools::shared::file_facts::Seen;
    use crate::tests;
    use wem_agent_core::agent::runtime::TaggedMessage;
    use wem_agent_core::model::vocabulary::Tag;

    /// 工作目录里的 a.txt（三行）与一份账上只带着给定事实的上下文。
    /// 标签的 key 按这个文件的真实路径归一（守卫查账时算的是同一个 key）。
    /// 两个目录随返回值交给调用方，绑到变量上活到用例结尾
    fn guarded(seens: Vec<Seen>) -> (tempfile::TempDir, tempfile::TempDir, ToolContext) {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        std::fs::write(dir.path().join("a.txt"), "l1\nl2\nl3\n").unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = tests::test_ctx(dir.path(), sessions_root.path());
        let path = dir.path().join("a.txt");
        let tags: Vec<Tag> = seens
            .into_iter()
            .map(|seen| seen.tag(FILE_SEEN, &path, &ctx.env.working_dir))
            .collect();
        let ctx = tests::with_facts(ctx, vec![TaggedMessage { seq: 0, tags }]);
        (dir, sessions_root, ctx)
    }

    fn coverage_of(ctx: &ToolContext, dir: &std::path::Path) -> Result<Coverage, String> {
        let path = dir.join("a.txt");
        let bytes = std::fs::read(&path).unwrap();
        coverage(ctx, &path, &bytes, &DefaultPrompt)
    }

    #[test]
    fn diff_reports_stats_and_lines() {
        let d = compute_diff("a\nb\nc\n", "a\nB\nc\n");
        assert!(d.starts_with("+1 −1"), "统计行在前: {d}");
        assert!(d.contains("-   2 b"), "删除行带旧行号");
        assert!(d.contains("+   2 B"), "新增行带新行号");
        assert!(d.contains("@@"));
    }

    /// 三种拒绝各说各的：没读过（含删过）、读后被外部改过、要改的行没读过；
    /// 同一版本的几段合并成覆盖，整文件标记恒够
    #[tokio::test]
    async fn the_guard_judges_version_first_then_ranges() {
        let seen = |version: &str, ranges: Option<Vec<[usize; 2]>>| Seen {
            version: version.into(),
            ranges,
            exists: true,
        };

        let (dir, _root, ctx) = guarded(vec![]);
        let error = coverage_of(&ctx, dir.path()).unwrap_err();
        assert!(error.contains("has not been read"), "{error}");

        let (dir, _root, ctx) = guarded(vec![Seen::deleted()]);
        let error = coverage_of(&ctx, dir.path()).unwrap_err();
        assert!(
            error.contains("has not been read"),
            "删过等于没看过: {error}"
        );

        let (dir, _root, ctx) = guarded(vec![seen("stale", None)]);
        let error = coverage_of(&ctx, dir.path()).unwrap_err();
        assert!(error.contains("modified since"), "{error}");

        // 同一版本、只读过 1-2：整文件覆盖不够，1-2 够，并上 3-3 就够
        let version = content_version(b"l1\nl2\nl3\n");
        let (dir, _root, ctx) = guarded(vec![seen(&version, Some(vec![[1, 2]]))]);
        let cov = coverage_of(&ctx, dir.path()).unwrap();
        let error = require(&cov, &[[1, 3]], &DefaultPrompt).unwrap_err();
        assert!(error.contains("3-3"), "要点名没读过的行区间: {error}");
        assert!(require(&cov, &[[1, 2]], &DefaultPrompt).is_ok());

        // 夹在中间没读过的段与两头没读过的段都点名
        assert_eq!(
            uncovered(&[[1, 10]], &[[3, 4], [7, 8]]),
            vec![(1, 2), (5, 6), (9, 10)]
        );
        assert_eq!(
            uncovered(&[[1, 10]], &[[1, 10]]),
            Vec::<(usize, usize)>::new()
        );
        assert_eq!(
            uncovered(&[[1, 0]], &[]),
            Vec::<(usize, usize)>::new(),
            "空文件没有要覆盖的行"
        );

        let (dir, _root, ctx) = guarded(vec![
            seen(&version, Some(vec![[1, 2]])),
            seen(&version, Some(vec![[3, 3]])),
        ]);
        let cov = coverage_of(&ctx, dir.path()).unwrap();
        assert!(
            require(&cov, &[[1, 3]], &DefaultPrompt).is_ok(),
            "同版本的几段合并成全文"
        );

        let (dir, _root, ctx) = guarded(vec![seen(&version, None)]);
        let cov = coverage_of(&ctx, dir.path()).unwrap();
        assert!(
            require(&cov, &[[1, 3]], &DefaultPrompt).is_ok(),
            "整文件标记恒够"
        );
    }
}
