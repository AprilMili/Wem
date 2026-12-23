//! 落盘执行与定位：编辑守卫 → 快照 → 逐 hunk 匹配 → 写盘，逐文件原子。
//!
//! 守卫查账（shared::edit_guard）：先按内容版本判「看过的是不是这一版」，再按每个
//! hunk 在当前文件里的行区间判「要改的行读没读过」。写完贴 file.seen：模型读过旧版本、
//! 补丁只动了 hunk，其余行在新版本里原样——所以贴的是「旧版本的覆盖平移到新版本
//! ∪ 各 hunk 的新区间」，只贴 hunk 会把「它知道的」说成「没看过」。

use crate::agent::storage::{SharedSnapshots, write_atomic};
use crate::agent::tools::ToolContext;
use crate::agent::tools::file_facts::{Seen, content_version};
use crate::agent::tools::shared::edit_guard;
use crate::agent::tools::shared::paths::resolve_path;
use wem_agent_core::agent::runtime::Prompt;
use wem_agent_core::model::vocabulary::{FILE_SEEN, Tag};

use super::patch::{FileOp, Hunk};

// ─── 执行器（逐文件原子）──────────────────────────────────────

pub(super) struct FileResult {
    pub(super) path: String,
    pub(super) success: bool,
    pub(super) message: String,
    /// 成功落盘的事实标签（失败的文件不贴：失败的事实不是「看过」）
    pub(super) seen: Option<Tag>,
}

impl FileResult {
    fn failed(path: &str, message: String) -> Self {
        Self {
            path: path.to_string(),
            success: false,
            message,
            seen: None,
        }
    }

    fn done(path: &str, message: String, seen: Tag) -> Self {
        Self {
            path: path.to_string(),
            success: true,
            message,
            seen: Some(seen),
        }
    }
}

/// 执行所有文件操作，逐文件原子提交。
pub(super) async fn execute_patch(
    ops: &[FileOp],
    snapshots: &SharedSnapshots,
    prompt: &dyn Prompt,
    ctx: &ToolContext,
) -> Vec<FileResult> {
    let mut results = Vec::new();

    for op in ops {
        let result = match op {
            FileOp::Update { path, hunks } => {
                execute_update(path, hunks, snapshots, prompt, ctx).await
            }
            FileOp::Add { path, content } => execute_add(path, content, snapshots, ctx).await,
            FileOp::Delete { path } => execute_delete(path, snapshots, prompt, ctx).await,
        };
        results.push(result);
    }

    results
}

/// 执行 Update：守卫 → 快照 → 逐 hunk 替换 → 全部成功才写入（文件级原子）。
async fn execute_update(
    path: &str,
    hunks: &[Hunk],
    snapshots: &SharedSnapshots,
    prompt: &dyn Prompt,
    ctx: &ToolContext,
) -> FileResult {
    let full_path = resolve_path(path, &ctx.env.working_dir);
    let mut content = match tokio::fs::read_to_string(&full_path).await {
        Ok(c) => c,
        Err(e) => return FileResult::failed(path, format!("Failed to read: {}", e)),
    };
    // 应用前的完整内容副本（成功后计算整文件 diff 输出，供 UI 展示变更）
    let original = content.clone();

    // CRLF 兼容：read_file 输出的行是 LF（剥离 \r），但文件内容可能是 CRLF（Windows）。
    // 检测到 CRLF 时，hunk 的 old/new 文本的 \n 转 \r\n 再匹配，写回保持原格式。
    let crlf = content.contains("\r\n");

    // 「先读后写」查账：看过的是磁盘上这一版，且要改的每一行都在看过的范围里。
    // 定位先于守卫：hunk 落在当前文件的哪几行，要按上下文真匹配出来才能判
    let coverage = match edit_guard::coverage(ctx, &full_path, content.as_bytes(), prompt) {
        Ok(coverage) => coverage,
        Err(message) => return FileResult::failed(path, message),
    };
    // 补丁前模型看过的行（旧版本坐标）：写完后平移到新版本，并上 hunk 的新区间贴回去
    let prior = coverage.ranges().map(|ranges| ranges.to_vec());
    let located = match locate_all(&content, hunks, crlf) {
        Ok(located) => located,
        Err(message) => return FileResult::failed(path, message),
    };
    let hunk_lines: Vec<[usize; 2]> = located
        .iter()
        .map(|(spot, _)| spot.lines(&content))
        .collect();
    if let Err(message) = edit_guard::require(&coverage, &hunk_lines, prompt) {
        return FileResult::failed(path, message);
    }

    // 落盘前存快照（撤销的数据层；本轮首编辑开点、同文件一次）
    let _ = snapshots.open_point(&ctx.ident.scope_id, &ctx.ident.agent_id);
    let _ = snapshots.save_file(&ctx.ident.scope_id, &ctx.ident.agent_id, &full_path);

    // 从后往前应用：后面的改动不动前面的位置，预先定位的字节区间一直有效。
    // 落点先排好序，重叠的 hunk（坏补丁）在排序后一眼可见，不替模型猜怎么合
    let mut located = located;
    located.sort_by_key(|(spot, _)| std::cmp::Reverse(spot.start()));
    if let Some(message) = overlapping(&located, &content) {
        return FileResult::failed(path, message);
    }
    // 每处改动：(旧行区间, 新行区间)：旧区间用来平移先前的覆盖，新区间并进覆盖
    let mut edits: Vec<([usize; 2], Option<[usize; 2]>)> = Vec::new();
    for (spot, new) in &located {
        // 每处落点在新内容里的行区间：排在它前面的 hunk 还没应用、排在它后面的
        // 已经应用完，此刻内容里它所在的行号就是最终行号
        let old_lines = spot.lines(&original);
        let new_lines = spot.apply(&mut content, new, crlf);
        edits.push((old_lines, new_lines));
    }
    edits.sort_unstable();

    match write_atomic(&full_path, content.as_bytes()) {
        Ok(()) => FileResult::done(
            path,
            format!(
                "Applied {} hunk(s) in {}:\n{}",
                located.len(),
                path,
                edit_guard::compute_diff(&original, &content)
            ),
            coverage_after(
                content_version(content.as_bytes()),
                prior.as_deref(),
                &edits,
            )
            .tag(FILE_SEEN, &full_path, &ctx.env.working_dir),
        ),
        Err(e) => FileResult::failed(path, format!("Failed to write: {}", e)),
    }
}

/// 补丁写完后的覆盖：先前看过的行平移到新版本，再并上各 hunk 的新区间。
/// 先前是整文件（None）仍是整文件；没看过（守卫不会放行到这里）按空集算
fn coverage_after(
    version: String,
    prior: Option<&[[usize; 2]]>,
    edits: &[([usize; 2], Option<[usize; 2]>)],
) -> Seen {
    let Some(prior) = prior else {
        return Seen::whole(version);
    };
    let shifts: Vec<([usize; 2], usize)> = edits
        .iter()
        .map(|(old, new)| (*old, new.map_or(0, |[start, end]| end - start + 1)))
        .collect();
    let mut ranges = translate(prior, &shifts);
    ranges.extend(edits.iter().filter_map(|(_, new)| *new));
    Seen::ranged(version, edit_guard::merge(&mut ranges))
}

/// 把旧版本坐标的覆盖按各处改动平移到新版本：改动之前的行不动，之后的行按行数差
/// 平移，被改掉的那段没有像（它的新文本由 hunk 自己的区间补上）。
/// edits 是 (旧行区间, 新行数)，按旧行区间升序且互不相交
fn translate(known: &[[usize; 2]], edits: &[([usize; 2], usize)]) -> Vec<[usize; 2]> {
    let shifted = |line: usize, shift: isize| (line as isize + shift) as usize;
    let mut out = Vec::new();
    'known: for &[start, end] in known {
        let mut cursor = start;
        let mut shift: isize = 0;
        for &([from, to], new_len) in edits {
            let old_len = (to - from + 1) as isize;
            if to < cursor {
                // 改动在已知段之前：整段平移
                shift += new_len as isize - old_len;
                continue;
            }
            if from > end {
                // 改动在已知段之后：与它无关
                break;
            }
            // 改动与已知段相交：相交之前的部分原样留下，相交的那段被改掉
            if from > cursor {
                out.push([shifted(cursor, shift), shifted(from - 1, shift)]);
            }
            cursor = to + 1;
            shift += new_len as isize - old_len;
            if cursor > end {
                continue 'known;
            }
        }
        if cursor <= end {
            out.push([shifted(cursor, shift), shifted(end, shift)]);
        }
    }
    out
}

// ─── 定位：每个 hunk 在当前内容里的落点 ─────────────────────────

/// 一个 hunk 的落点：精确命中是字节区间；忽略行尾空白的命中是行区间
enum Spot {
    Exact { at: usize, len: usize },
    Trimmed { from: usize, to: usize },
}

impl Spot {
    /// 落点的起始字节
    fn start(&self) -> usize {
        match self {
            Self::Exact { at, .. } => *at,
            Self::Trimmed { from, .. } => *from,
        }
    }

    /// 落点的行区间（1-based，含端点）：守卫按它判「要改的行读没读过」
    fn lines(&self, content: &str) -> [usize; 2] {
        let (from, len) = match self {
            Self::Exact { at, len } => (*at, *len),
            Self::Trimmed { from, to } => (*from, to - from),
        };
        [
            line_at(content, from),
            line_at(content, from + len.saturating_sub(1)),
        ]
    }

    /// 替换掉这一处，交回新文本落在新内容里的行区间（纯删除没有新行 → None）
    fn apply(&self, content: &mut String, new: &str, crlf: bool) -> Option<[usize; 2]> {
        let from = self.start();
        // 替换后的文本：行尾空白命中且原文以换行收尾时，新文本也补上换行
        match self {
            Self::Exact { len, .. } => {
                content.replace_range(from..from + len, new);
                if new.is_empty() {
                    return None;
                }
                let end = from + new.len();
                return Some([line_at(content, from), line_at(content, end - 1)]);
            }
            Self::Trimmed { to, .. } => {
                let mut replacement = new.to_string();
                if content[from..*to].ends_with('\n') && !replacement.ends_with('\n') {
                    replacement.push_str(if crlf { "\r\n" } else { "\n" });
                }
                content.replace_range(from..*to, &replacement);
                if replacement.is_empty() {
                    return None;
                }
                let end = from + replacement.len();
                // 替换文本以换行收尾时，那个换行开的是下一行，不算进区间
                let last = if replacement.ends_with('\n') {
                    end - 1
                } else {
                    end
                };
                return Some([line_at(content, from), line_at(content, last - 1)]);
            }
        }
    }
}

/// 逐 hunk 定位。失败信息带该 hunk 的首行摘要——模型能定点修正而不是整文件重猜
fn locate_all(content: &str, hunks: &[Hunk], crlf: bool) -> Result<Vec<(Spot, String)>, String> {
    hunks
        .iter()
        .enumerate()
        .map(|(index, hunk)| {
            let old = convert(&hunk.old_text, crlf);
            let new = convert(&hunk.new_text, crlf);
            locate(content, &old, index).map(|spot| (spot, new))
        })
        .collect()
}

fn convert(text: &str, crlf: bool) -> String {
    if crlf {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    }
}

/// 第 offset 字节所在行的行号（1-based）；按字节数换行，不要求偏移落在字符边界
fn line_at(content: &str, offset: usize) -> usize {
    content.as_bytes()[..offset.min(content.len())]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

/// 定位一个 hunk：精确且唯一优先；精确匹配不到时退一步忽略行尾空白再找
///（手写的上下文常与文件的行尾空白不一致，而这与语义无关）
fn locate(content: &str, old: &str, index: usize) -> Result<Spot, String> {
    let head: String = old.lines().next().unwrap_or("").chars().take(60).collect();
    if old.is_empty() {
        return Err(format!(
            "Hunk {}: pure-insert hunk without context — include a few surrounding lines so it can be located",
            index + 1
        ));
    }
    let count = content.matches(old).count();
    if count > 1 {
        return Err(format!(
            "Hunk {} failed: context matches {count} places (ambiguous, starts with: {head:?}). Add more surrounding lines.",
            index + 1
        ));
    }
    if count == 1 {
        // 匹配数是 1：位置必然找得到
        let at = content.find(old).expect("恰好一处匹配");
        return Ok(Spot::Exact { at, len: old.len() });
    }
    match locate_trimmed(content, old) {
        Some((start, lines)) => {
            let (from, to) = span_of_lines(content, start, lines);
            Ok(Spot::Trimmed { from, to })
        }
        None => Err(format!(
            "Hunk {} failed: context not found (starts with: {head:?}).{} Re-read the file and retry.",
            index + 1,
            closest_hint(content, old)
        )),
    }
}

/// 排好序的落点里相邻两处有没有共用字节：那是模型把同一段改了两遍，各改各的会
/// 静默吞掉一处。点名重叠处的行号，让它合成一个 hunk
fn overlapping(located: &[(Spot, String)], content: &str) -> Option<String> {
    for pair in located.windows(2) {
        let (later, _) = &pair[0];
        let (earlier, _) = &pair[1];
        let earlier_end = match earlier {
            Spot::Exact { at, len } => at + len,
            Spot::Trimmed { to, .. } => *to,
        };
        if later.start() < earlier_end {
            return Some(format!(
                "Hunks overlap around line {} — merge them into one hunk",
                line_at(content, earlier.start())
            ));
        }
    }
    None
}

// ─── 定位辅助：模糊匹配与失败提示 ─────────────────────────────

/// 忽略行尾空白的定位：返回 (起始行号 0-based, 行数)。
/// 只接受唯一命中——多处命中与精确匹配一样是歧义，交给上层报错。
/// 行尾空白（编辑器补的空格、行尾 \t）与语义无关，不该让整次 patch 失败
fn locate_trimmed(content: &str, old: &str) -> Option<(usize, usize)> {
    let old_lines: Vec<&str> = old.lines().collect();
    if old_lines.is_empty() {
        return None;
    }
    let lines: Vec<&str> = content.lines().collect();
    if old_lines.len() > lines.len() {
        return None;
    }
    let mut hit: Option<usize> = None;
    for start in 0..=lines.len() - old_lines.len() {
        let matches = old_lines
            .iter()
            .zip(&lines[start..start + old_lines.len()])
            .all(|(o, c)| o.trim_end() == c.trim_end());
        if matches {
            if hit.is_some() {
                return None; // 多处命中：不算定位成功
            }
            hit = Some(start);
        }
    }
    hit.map(|start| (start, old_lines.len()))
}

/// 第 start 行到第 start+count 行在原文里的字节区间
fn span_of_lines(content: &str, start: usize, count: usize) -> (usize, usize) {
    let mut offsets = vec![0usize];
    for (i, ch) in content.char_indices() {
        if ch == '\n' {
            offsets.push(i + 1);
        }
    }
    let from = offsets.get(start).copied().unwrap_or(content.len());
    let to = offsets.get(start + count).copied().unwrap_or(content.len());
    (from, to)
}

/// 失败时给一条「最接近的现有行」：按首行的公共前缀找最相似的行，
/// 附行号与原文——模型据此一次改对，而不是整文件重猜
fn closest_hint(content: &str, old: &str) -> String {
    let head = old
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    if head.is_empty() {
        return String::new();
    }
    let mut best: Option<(usize, usize, &str)> = None; // (公共前缀长度, 行号, 行文本)
    for (i, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let score = head
            .chars()
            .zip(trimmed.chars())
            .take_while(|(a, b)| a == b)
            .count();
        if best.is_none_or(|(best_score, _, _)| score > best_score) {
            best = Some((score, i + 1, line));
        }
    }
    match best {
        Some((score, line_no, text)) if score >= 4 => {
            let shown: String = text.trim().chars().take(80).collect();
            format!(" closest existing line {line_no}: {shown:?}.")
        }
        _ => String::new(),
    }
}

// ─── 新建与删除 ─────────────────────────────────────────────

async fn execute_add(
    path: &str,
    content: &str,
    snapshots: &SharedSnapshots,
    ctx: &ToolContext,
) -> FileResult {
    let full_path = resolve_path(path, &ctx.env.working_dir);
    // 文件已存在 → 拒绝（Add 语义是新建，不是覆盖）
    match tokio::fs::try_exists(&full_path).await {
        Ok(false) => {}
        Ok(true) => {
            return FileResult::failed(
                path,
                "File already exists. Use Update File to modify it.".to_string(),
            );
        }
        // 判不清存在与否就不能按「新建」写下去：那会静默覆盖一个可能存在的文件
        Err(e) => {
            return FileResult::failed(
                path,
                format!("Failed to check {}: {}", full_path.display(), e),
            );
        }
    }
    // 新建也存快照：恢复时要知道「这个文件在编辑前不存在」（was_present = false）
    let _ = snapshots.open_point(&ctx.ident.scope_id, &ctx.ident.agent_id);
    let _ = snapshots.save_file(&ctx.ident.scope_id, &ctx.ident.agent_id, &full_path);
    // 父目录由原子写自己建：不留「建了目录却没写成」的中间态
    match write_atomic(&full_path, content.as_bytes()) {
        // 模型写下了整份内容：整文件都知道
        Ok(()) => FileResult::done(
            path,
            format!("Created ({} bytes)", content.len()),
            Seen::whole(content_version(content.as_bytes())).tag(
                FILE_SEEN,
                &full_path,
                &ctx.env.working_dir,
            ),
        ),
        Err(e) => FileResult::failed(path, format!("Failed to write: {}", e)),
    }
}

async fn execute_delete(
    path: &str,
    snapshots: &SharedSnapshots,
    prompt: &dyn Prompt,
    ctx: &ToolContext,
) -> FileResult {
    let full_path = resolve_path(path, &ctx.env.working_dir);
    // 删除与整文件覆盖同一纪律：看过的得是磁盘上这一版，且整份都看过——
    // 删的是 agent 看过的那份状态（快照只是撤销兜底）
    if let Ok(bytes) = tokio::fs::read(&full_path).await {
        let coverage = match edit_guard::coverage(ctx, &full_path, &bytes, prompt) {
            Ok(coverage) => coverage,
            Err(message) => return FileResult::failed(path, message),
        };
        let lines = edit_guard::line_count(&bytes);
        let required: Vec<[usize; 2]> = (lines > 0).then(|| vec![[1, lines]]).unwrap_or_default();
        if let Err(message) = edit_guard::require(&coverage, &required, prompt) {
            return FileResult::failed(path, message);
        }
    }
    // 删除前存快照：恢复要能还原被删的文件
    let _ = snapshots.open_point(&ctx.ident.scope_id, &ctx.ident.agent_id);
    let _ = snapshots.save_file(&ctx.ident.scope_id, &ctx.ident.agent_id, &full_path);
    match tokio::fs::remove_file(&full_path).await {
        // 删过的事实进账：同路径重建后按「没看过」处理，不拿旧版本误放行
        Ok(()) => FileResult::done(
            path,
            "Deleted".to_string(),
            Seen::deleted().tag(FILE_SEEN, &full_path, &ctx.env.working_dir),
        ),
        Err(e) => FileResult::failed(path, format!("Failed to delete: {}", e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ─── 定位辅助 ────────────────────────────────────────

    /// 行尾空白不同不该让定位失败；多处命中仍算歧义
    #[test]
    fn trimmed_locate_ignores_trailing_whitespace_only() {
        let content = "fn a() {\n    let x = 1;   \n    x\n}\n";
        assert_eq!(
            locate_trimmed(content, "    let x = 1;\n    x"),
            Some((1, 2)),
            "行尾空白差异应被容忍"
        );
        // 同一段出现两次 → 歧义，不定位
        let dup = "aaa\nbbb\naaa\nbbb\n";
        assert_eq!(locate_trimmed(dup, "aaa\nbbb"), None, "多处命中不定位");
        // 内容真的不同 → 不定位
        assert_eq!(locate_trimmed(content, "    let y = 1;\n    x"), None);
    }

    /// 失败提示给出最接近的现有行与行号
    #[test]
    fn closest_hint_points_at_similar_line() {
        let content = "fn main() {\n    println!(\"hi\");\n}\n";
        let hint = closest_hint(content, "    println!(\"hello\");");
        assert!(hint.contains("line 2"), "{hint}");
        assert!(hint.contains("println"), "{hint}");
    }

    /// 落点的行区间与替换：纯删除没有新区间，新增文本落在新内容的行号上
    #[test]
    fn spot_reports_lines_and_applies_from_the_end() {
        let mut content = String::from("a\nb\nc\nd\n");
        let spot = Spot::Exact { at: 2, len: 1 };
        assert_eq!(spot.lines(&content), [2, 2], "b 在第 2 行");
        assert_eq!(spot.apply(&mut content, "B2\nB3", false), Some([2, 3]));
        assert_eq!(content, "a\nB2\nB3\nc\nd\n");
        assert_eq!(
            Spot::Exact { at: 0, len: 2 }.apply(&mut content, "", false),
            None,
            "纯删除没有新行"
        );
        assert_eq!(content, "B2\nB3\nc\nd\n");
        // 重叠的两处按字节序排好后相邻比较：后一处的起点落在前一处结束之前
        let located = vec![
            (Spot::Exact { at: 4, len: 3 }, String::new()),
            (Spot::Exact { at: 2, len: 3 }, String::new()),
        ];
        assert!(overlapping(&located, &content).is_some());
        let disjoint = vec![
            (Spot::Exact { at: 4, len: 3 }, String::new()),
            (Spot::Exact { at: 0, len: 3 }, String::new()),
        ];
        assert!(overlapping(&disjoint, &content).is_none());
    }

    /// 平移：改动之前的已知段不动，之后的按行数差平移，与改动相交的只留相交前的部分
    /// 和相交之后剩下的那截
    #[test]
    fn translate_moves_known_ranges_across_edits() {
        // 第 1 行换成 3 行（多 2 行）：已知 3-4 平移成 5-6
        assert_eq!(translate(&[[3, 4]], &[([1, 1], 3)]), vec![[5, 6]]);
        // 删掉第 1-2 行（少 2 行）：已知 3-4 平移成 1-2
        assert_eq!(translate(&[[3, 4]], &[([1, 2], 0)]), vec![[1, 2]]);
        // 已知段跨过改动：相交前的部分原样留下，相交的后半段被改掉，剩下的按差平移
        assert_eq!(translate(&[[1, 4]], &[([2, 3], 1)]), vec![[1, 1], [3, 3]]);
        // 已知段在改动之后且不相交：按行数差平移
        assert_eq!(
            translate(&[[1, 1], [4, 5]], &[([2, 2], 3)]),
            vec![[1, 1], [6, 7]]
        );
        assert!(
            translate(&[[2, 2]], &[([1, 2], 0)]).is_empty(),
            "整段被改掉：没有像"
        );
    }
}
