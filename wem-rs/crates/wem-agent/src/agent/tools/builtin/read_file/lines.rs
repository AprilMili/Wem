//! read_file 的文本通道：落盘产物交给 artifact 续读，其余走行号视图
//! （流式算整份文件的版本、分页、超长行截断、续读提示），读完成功贴 file.seen。
//! 图片走 image.rs：那边不贴 file.seen，只按模型能力交摘要或会话快照。

use std::borrow::Cow;
use std::path::Path;

use tokio::io::{AsyncBufReadExt as _, BufReader};

use wem_agent_core::model::vocabulary::{ContentBlock, Tag};

use crate::agent::tools::ToolContext;
use crate::agent::tools::file_facts::{Seen, VersionHasher};
use wem_agent_core::model::vocabulary::FILE_SEEN;

use super::artifact::read_artifact;
use super::image::read_image;
use super::tool::{DEFAULT_MAX_LINES, MAX_LINE_CHARS};

/// 单个文件的读取产出（多文件批量时逐段拼接）
pub(super) struct FileSection {
    pub(super) text: String,
    pub(super) images: Vec<ContentBlock>,
    /// 读完成功的事实标签；什么都没读到的空范围没有
    pub(super) seen: Option<Tag>,
}

impl FileSection {
    pub(super) fn text(text: String, seen: Option<Tag>) -> Self {
        Self {
            text,
            images: Vec::new(),
            seen,
        }
    }
}

/// 读一个文件：文本按行号视图分页（line_numbers 关掉就只给正文），图片走多模态
/// 通道，落盘产物按字符范围续读——后两条路本来就没有行号，参数对它们不起作用
pub(super) async fn read_one(
    ctx: &ToolContext,
    path: &Path,
    offset: Option<usize>,
    limit: Option<usize>,
    line_numbers: bool,
) -> Result<FileSection, String> {
    // 图片文件走读图通道：不读文本（会 invalid utf-8 报错），按当前模型能力
    // 返回文字摘要或会话快照 + 带尺寸的 Image 块
    if ContentBlock::image_media_type(&path.to_string_lossy()).is_some() {
        return read_image(ctx, path).await;
    }
    // 落盘产物按字符范围读（见 artifact.rs）：它是工具结果里超长的那些，行号视图
    // 从第 1 行起一趟趟翻要很多次往返。图片先分派——二进制产物也存在同一个目录里
    if ctx.artifacts.is_artifact(path) {
        return read_artifact(ctx, path, offset, limit).await;
    }
    read_lines(ctx, path, offset, limit, line_numbers).await
}

/// 行号视图读文本。边读边喂版本：version 是整份文件的哈希，不是只读到的那一页；
/// 内存里只留这一页的行，大文件不会整个读进内存
async fn read_lines(
    ctx: &ToolContext,
    path: &Path,
    offset: Option<usize>,
    limit: Option<usize>,
    line_numbers: bool,
) -> Result<FileSection, String> {
    let failed = |error: std::io::Error| format!("Failed to read {}: {}", path.display(), error);
    let file = tokio::fs::File::open(path).await.map_err(failed)?;
    let mut reader = BufReader::new(file);
    let start = offset.unwrap_or(1).saturating_sub(1); // 1-based → 0-based
    // 缺省分页上限：不显式传 limit 时最多读 DEFAULT_MAX_LINES 行——
    // 大文件默认全读会把上下文一次烧光（模型被迫重读时又有续读提示）。
    // 下限 1：limit=0 会给出「showing lines 3-2」这种自相矛盾的续读提示
    let limit = limit.unwrap_or(DEFAULT_MAX_LINES).max(1);
    let mut hasher = VersionHasher::new();
    let mut total = 0usize;
    let mut out = String::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = reader.read_until(b'\n', &mut line).await.map_err(failed)?;
        if read == 0 {
            break;
        }
        hasher.update(&line);
        let text = std::str::from_utf8(&line)
            .map_err(|error| format!("Failed to read {}: {}", path.display(), error))?;
        // 与 str::lines 同口径：去掉行尾的 \n 与 \r\n；末行没有换行符就原样
        let body = match text.strip_suffix('\n') {
            Some(body) => body.strip_suffix('\r').unwrap_or(body),
            None => text,
        };
        let index = total;
        total += 1;
        if index >= start && index < start + limit {
            // 行号格式：4 位右对齐 + tab + 内容（真实行号，从 start+1 起）；
            // 超长单行截断（压缩产物一行几 MB）
            if line_numbers {
                out.push_str(&format!("{:>4}\t{}\n", index + 1, shown_line(body)));
            } else {
                out.push_str(&shown_line(body));
                out.push('\n');
            }
        }
    }
    let version = hasher.finish();
    if start >= total {
        // 空文件：什么都没有就是它的全部，算整文件看过；别的空范围什么都没看到
        let seen =
            (total == 0).then(|| Seen::whole(version).tag(FILE_SEEN, path, &ctx.env.working_dir));
        return Ok(FileSection::text(
            format!("(empty range: file has {total} lines)\n"),
            seen,
        ));
    }
    let end = (start + limit).min(total);
    // 没读到头写明续读方式（模型不必凭猜补读）
    if end < total {
        out.push_str(&format!(
            "(showing lines {}-{} of {}; use offset={} to continue)\n",
            start + 1,
            end,
            total,
            end + 1
        ));
    }
    let seen =
        Seen::ranged(version, vec![[start + 1, end]]).tag(FILE_SEEN, path, &ctx.env.working_dir);
    Ok(FileSection::text(out, Some(seen)))
}

/// 超过 MAX_LINE_CHARS 的单行截断显示
fn shown_line(line: &str) -> Cow<'_, str> {
    if line.chars().count() > MAX_LINE_CHARS {
        let cut = line
            .char_indices()
            .nth(MAX_LINE_CHARS)
            .map(|(idx, _)| idx)
            .unwrap_or(line.len());
        format!(
            "{}... [line truncated at {MAX_LINE_CHARS} chars]",
            &line[..cut]
        )
        .into()
    } else {
        line.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::tools::file_facts::{Seen, content_version};
    use crate::tests;

    /// 读到的区间就是标签里的区间：整份文件的版本、本次看到的行；续读页从 offset 起
    #[tokio::test]
    async fn a_read_tags_the_whole_file_version_and_the_seen_lines() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        std::fs::write(dir.path().join("a.txt"), "l1\r\nl2\nl3").unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = tests::test_ctx(dir.path(), sessions_root.path());

        let page = read_one(
            &ctx,
            &dir.path().join("a.txt"),
            Some(2),
            Some(1),
            /*line_numbers*/ true,
        )
        .await
        .unwrap();
        assert_eq!(
            page.text,
            "   2\tl2\n(showing lines 2-2 of 3; use offset=3 to continue)\n"
        );
        let seen: Seen = serde_json::from_value(page.seen.expect("读到内容就贴标签").data).unwrap();
        assert_eq!(
            seen,
            Seen::ranged(content_version(b"l1\r\nl2\nl3"), vec![[2, 2]])
        );

        // 空文件：整文件看过（它本来就是空的）；越界读什么都没看到，不贴
        std::fs::write(dir.path().join("empty.txt"), "").unwrap();
        let empty = read_one(
            &ctx,
            &dir.path().join("empty.txt"),
            None,
            None,
            /*line_numbers*/ true,
        )
        .await
        .unwrap();
        let seen: Seen = serde_json::from_value(empty.seen.expect("空文件贴整文件").data).unwrap();
        assert_eq!(seen, Seen::whole(content_version(b"")));
        let beyond = read_one(
            &ctx,
            &dir.path().join("a.txt"),
            Some(9),
            None,
            /*line_numbers*/ true,
        )
        .await
        .unwrap();
        assert!(beyond.seen.is_none(), "越界的空范围什么都没看到");
        assert!(beyond.text.contains("file has 3 lines"));
    }

    /// 行号视图的格式：CRLF 文件读成 LF 行（\r 不进正文）、超长单行截断；
    /// 两行都读到头，没有续读提示
    #[tokio::test]
    async fn line_view_strips_crlf_and_truncates_long_lines() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let long = format!("{}\r\n", "x".repeat(MAX_LINE_CHARS + 10));
        std::fs::write(dir.path().join("crlf.txt"), format!("a\r\n{long}")).unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let ctx = tests::test_ctx(dir.path(), sessions_root.path());
        let page = read_one(
            &ctx,
            &dir.path().join("crlf.txt"),
            None,
            None,
            /*line_numbers*/ true,
        )
        .await
        .unwrap();
        assert!(page.text.starts_with("   1\ta\n   2\t"), "{}", page.text);
        assert!(page.text.contains("[line truncated at"));
        assert_eq!(page.text.lines().count(), 2, "两行、没有续读提示");
    }
}
