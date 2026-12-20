//! 块树 ↔ Markdown。导出是 text 的 Markdown 形式，和纯文本走同一个遍历；导入在这里。
//!
//! 解析按 CommonMark 加 GFM（表格、任务列表、删除线、提示块标记）和 $ 公式。块级结构进
//! 块树：标题、段落、代码块、公式块、分割线、表格、引用、列表和它的嵌套；HTML 按行内文字
//! 原样留下，标签当文字显示。列表项的第一段是它自己的正文，其余段落和嵌套列表是它的子块。
//! 一段只有一张图、一个 wem 链接或一个 $$ 公式时，整段是一块。块 ID 都是新的：导入是一次性
//! 动作，不是同步。
//! 解析完过一遍规则，不合规的树不交出去。

use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd,
};
use serde_json::{Map, Value};

use super::text::{CALLOUTS, TextForm, block_text, text};
use crate::editing::{RuleError, check};
use crate::tree::{BlockNode, BlockProps, DocTree};
use crate::wemd::new_id;

// ─── 入口 ────────────────────────────────────────────────────────

/// 几个块写成 Markdown，块之间空一行。导出文件、复制几块用。
pub fn to_markdown(blocks: &[BlockNode]) -> String {
    text(blocks, TextForm::Markdown)
}

/// 一块写成 Markdown，容器连子块一起。复制一块用。
pub fn block_to_markdown(block: &BlockNode) -> String {
    block_text(block, TextForm::Markdown)
}

/// Markdown 写成块序列，是 to_markdown 的逆。解析出来的树要过规则，过不了就报错。
pub fn from_markdown(markup: &str) -> Result<Vec<BlockNode>, RuleError> {
    let mut builder = Builder::default();
    for event in Parser::new_ext(markup, options()) {
        builder.event(event);
    }
    builder.finish();
    let tree = DocTree {
        id: new_id(),
        title: String::new(),
        props: BlockProps::new(),
        children: builder.root,
    };
    check(&tree)?;
    Ok(tree.children)
}

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_GFM
}

// ─── 解析 ────────────────────────────────────────────────────────

/// 正在收的行内内容。收完才知道它成什么块。
enum Pending<'a> {
    Paragraph(Vec<Event<'a>>),
    Heading(HeadingLevel, Vec<Event<'a>>),
    Cell(Vec<Event<'a>>),
}

struct Table {
    aligns: Vec<Alignment>,
    rows: Vec<Vec<String>>,
    row: Vec<String>,
}

/// 把事件流堆成树。open 里是开着没关的容器（列表、列表项、引用），新块放进最里面那一层；
/// 容器关上时弹出来，放进它外面那一层。
#[derive(Default)]
struct Builder<'a> {
    root: Vec<BlockNode>,
    open: Vec<BlockNode>,
    pending: Option<Pending<'a>>,
    /// 开着的代码块：语言和正文。
    code: Option<(Option<String>, String)>,
    table: Option<Table>,
}

impl<'a> Builder<'a> {
    fn event(&mut self, event: Event<'a>) {
        if self.verbatim(&event) {
            return;
        }
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(end) => self.end(end),
            inline => self.inline(inline),
        }
    }

    /// 代码块里的文字原样进正文，不当 Markdown 看。
    fn verbatim(&mut self, event: &Event<'a>) -> bool {
        let Some((_, source)) = &mut self.code else {
            return false;
        };
        match event {
            Event::Text(text) => source.push_str(text),
            Event::End(TagEnd::CodeBlock) => return false,
            _ => {}
        }
        true
    }

    fn start(&mut self, tag: Tag<'a>) {
        match tag {
            Tag::Paragraph => {
                self.flush();
                self.pending = Some(Pending::Paragraph(Vec::new()));
            }
            Tag::Heading { level, .. } => {
                self.flush();
                self.pending = Some(Pending::Heading(level, Vec::new()));
            }
            Tag::BlockQuote(kind) => {
                self.flush();
                self.open.push(quote_block(kind));
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                self.code = Some((language_of(kind), String::new()));
            }
            Tag::HtmlBlock => {
                self.flush();
                self.pending = Some(Pending::Paragraph(Vec::new()));
            }
            Tag::List(start) => {
                self.flush();
                let mut props = Map::new();
                props.insert("ordered".to_string(), Value::from(start.is_some()));
                if let Some(start) = start.filter(|start| *start != 1) {
                    props.insert("start".to_string(), Value::from(start));
                }
                self.open.push(block("list", props));
            }
            Tag::Item => {
                self.flush();
                self.open.push(block("list_item", Map::new()));
            }
            Tag::Table(aligns) => {
                self.flush();
                self.table = Some(Table {
                    aligns,
                    rows: Vec::new(),
                    row: Vec::new(),
                });
            }
            // 表头行没有自己的 TableRow 标签，开表头就是开一行
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.row = Vec::new();
                }
            }
            Tag::TableCell => {
                self.flush();
                self.pending = Some(Pending::Cell(Vec::new()));
            }
            Tag::FootnoteDefinition(_) | Tag::MetadataBlock(_) => self.flush(),
            Tag::Emphasis
            | Tag::Strong
            | Tag::Strikethrough
            | Tag::Link { .. }
            | Tag::Image { .. } => self.inline(Event::Start(tag)),
        }
    }

    fn end(&mut self, end: TagEnd) {
        match end {
            TagEnd::Paragraph | TagEnd::Heading(_) => self.flush(),
            TagEnd::BlockQuote | TagEnd::Item | TagEnd::List(_) => self.close_container(),
            TagEnd::CodeBlock => {
                let (language, source) = self.code.take().expect("代码块开着才有关闭");
                // 解析器把最后一行的换行也给进来；代码块的正文不以换行结尾
                let source = source.strip_suffix('\n').unwrap_or(&source).to_string();
                let mut props = Map::new();
                if let Some(language) = language {
                    props.insert("language".to_string(), Value::from(language));
                }
                self.push(block_with("code_block", Some(source), props));
            }
            TagEnd::Table => {
                let table = self.table.take().expect("表格开着才有关闭");
                self.push(block_with("table", Some(table_source(&table)), Map::new()));
            }
            TagEnd::TableHead => self.close_row(),
            TagEnd::TableCell => self.flush(),
            TagEnd::TableRow => self.close_row(),
            TagEnd::HtmlBlock | TagEnd::FootnoteDefinition | TagEnd::MetadataBlock(_) => {
                self.flush()
            }
            TagEnd::Emphasis
            | TagEnd::Strong
            | TagEnd::Strikethrough
            | TagEnd::Link
            | TagEnd::Image => self.inline(Event::End(end)),
        }
    }

    fn close_row(&mut self) {
        if let Some(table) = &mut self.table {
            let row = std::mem::take(&mut table.row);
            table.rows.push(row);
        }
    }

    /// 行内事件进正在收的那一段。没有段落标签的文字（紧凑列表项）也当一段收。
    fn inline(&mut self, event: Event<'a>) {
        if let Event::TaskListMarker(checked) = event {
            if let Some(item) = self.open.last_mut()
                && item.block_type == "list_item"
                && item.children.is_empty()
            {
                item.props
                    .insert("checked".to_string(), Value::from(checked));
            }
            return;
        }
        if let (None, Event::Rule) = (&self.pending, &event) {
            self.push(block("thematic_break", Map::new()));
            return;
        }
        let pending = self
            .pending
            .get_or_insert_with(|| Pending::Paragraph(Vec::new()));
        match pending {
            Pending::Paragraph(events) | Pending::Heading(_, events) | Pending::Cell(events) => {
                events.push(event)
            }
        }
    }

    /// 收完的一段成什么块。
    fn flush(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        match pending {
            Pending::Paragraph(events) => {
                if let Some(block) = sole_block(&events) {
                    self.push(block);
                    return;
                }
                let source = inline_markdown(&events);
                if source.trim().is_empty() {
                    return;
                }
                self.push(block_with("paragraph", Some(source), Map::new()));
            }
            Pending::Heading(level, events) => {
                let mut props = Map::new();
                props.insert("level".to_string(), Value::from(level as u64));
                self.push(block_with("heading", Some(inline_markdown(&events)), props));
            }
            Pending::Cell(events) => {
                // 格子里不能换行，表格一行一块
                let source = inline_markdown(&events).replace('\n', " ");
                if let Some(table) = &mut self.table {
                    table.row.push(source);
                }
            }
        }
    }

    fn close_container(&mut self) {
        self.flush();
        let Some(mut node) = self.open.pop() else {
            return;
        };
        if node.block_type == "list_item" {
            promote_first_paragraph(&mut node);
        }
        self.push(node);
    }

    fn push(&mut self, node: BlockNode) {
        match self.open.last_mut() {
            Some(parent) => parent.children.push(node),
            None => self.root.push(node),
        }
    }

    fn finish(&mut self) {
        self.flush();
        while !self.open.is_empty() {
            self.close_container();
        }
    }
}

// ─── 块 ──────────────────────────────────────────────────────────

fn block(block_type: &str, props: BlockProps) -> BlockNode {
    BlockNode {
        id: new_id(),
        block_type: block_type.to_string(),
        content: None,
        reference: None,
        props,
        children: Vec::new(),
    }
}

fn block_with(block_type: &str, content: Option<String>, props: BlockProps) -> BlockNode {
    BlockNode {
        content,
        ..block(block_type, props)
    }
}

fn reference_block(block_type: &str, target: &str, props: BlockProps) -> BlockNode {
    BlockNode {
        reference: Some(target.to_string()),
        ..block(block_type, props)
    }
}

/// 引用块。带类型标记的是提示块，图标按对照表。
fn quote_block(kind: Option<BlockQuoteKind>) -> BlockNode {
    let Some(kind) = kind else {
        return block("blockquote", Map::new());
    };
    let name = match kind {
        BlockQuoteKind::Note => "NOTE",
        BlockQuoteKind::Tip => "TIP",
        BlockQuoteKind::Important => "IMPORTANT",
        BlockQuoteKind::Warning => "WARNING",
        BlockQuoteKind::Caution => "CAUTION",
    };
    let (_, emoji) = CALLOUTS
        .iter()
        .find(|(listed, _)| *listed == name)
        .expect("五种标记都在对照表里");
    let mut props = Map::new();
    props.insert("emoji".to_string(), Value::from(*emoji));
    block("callout", props)
}

fn language_of(kind: CodeBlockKind<'_>) -> Option<String> {
    // info 串的第一个词是语言，后面是别的属性；text 就是没有语言
    match kind {
        CodeBlockKind::Fenced(info) => info
            .split_whitespace()
            .next()
            .filter(|language| *language != "text")
            .map(str::to_string),
        CodeBlockKind::Indented => None,
    }
}

/// 列表项的第一段是它自己的正文，其余留在子块里。
fn promote_first_paragraph(item: &mut BlockNode) {
    if item.content.is_some()
        || !item
            .children
            .first()
            .is_some_and(|first| first.block_type == "paragraph")
    {
        return;
    }
    let first = item.children.remove(0);
    item.content = first.content;
}

/// 一段只有一个东西时不成段落：一张图是图片块，一个 wem 链接按地址是文档引用、嵌入块或
/// 资源块，一个 $$ 公式是公式块。图片的地址是 wem://asset/<id> 时，资源 ID 就是它的 ref。
fn sole_block(events: &[Event<'_>]) -> Option<BlockNode> {
    let meaningful: Vec<&Event<'_>> = events
        .iter()
        .filter(|event| !matches!(event, Event::Text(text) if text.trim().is_empty()))
        .collect();
    if let [Event::DisplayMath(source)] = meaningful.as_slice() {
        return Some(block_with(
            "math_block",
            Some(source.trim().to_string()),
            Map::new(),
        ));
    }
    let [first, inner @ .., last] = meaningful.as_slice() else {
        return None;
    };
    let inner_text = || -> String {
        inner
            .iter()
            .filter_map(|event| match event {
                Event::Text(text) => Some(text.to_string()),
                _ => None,
            })
            .collect()
    };
    let only_text = inner.iter().all(|event| matches!(event, Event::Text(_)));
    let with_caption = |caption: String, target: &str, block_type: &str| {
        let mut props = Map::new();
        if !caption.is_empty() && caption != target {
            props.insert("caption".to_string(), Value::from(caption));
        }
        Some(reference_block(block_type, target, props))
    };
    match (first, last) {
        (Event::Start(Tag::Image { dest_url, .. }), Event::End(TagEnd::Image)) if only_text => {
            // 资源的地址认出 ID；别的地址（网址、路径）整个是 ref
            let target = wem_target(dest_url)
                .filter(|(block_type, _)| *block_type == "file")
                .map(|(_, id)| id)
                .unwrap_or(dest_url);
            let mut props = Map::new();
            let caption = inner_text();
            if !caption.is_empty() {
                props.insert("caption".to_string(), Value::from(caption));
            }
            Some(reference_block("image", target, props))
        }
        (Event::Start(Tag::Link { dest_url, .. }), Event::End(TagEnd::Link)) if only_text => {
            let (block_type, target) = wem_target(dest_url)?;
            with_caption(inner_text(), target, block_type)
        }
        _ => None,
    }
}

/// wem 协议的地址认回引用块的类型：wem://doc/<id>、wem://block/<id>、wem://asset/<id>。
fn wem_target(url: &str) -> Option<(&'static str, &str)> {
    let rest = url.strip_prefix("wem://")?;
    let (kind, id) = rest.split_once('/')?;
    let block_type = match kind {
        "doc" => "document_ref",
        "block" => "embed",
        "asset" => "file",
        _ => return None,
    };
    (!id.is_empty() && !id.contains('/')).then_some((block_type, id))
}

// ─── 行内 ────────────────────────────────────────────────────────

/// 一串行内事件写回行内 Markdown，块里存的正文就是它。
fn inline_markdown(events: &[Event<'_>]) -> String {
    let mut out = String::new();
    let mut links: Vec<(&str, &str)> = Vec::new();
    for event in events {
        match event {
            Event::Text(text) => out.push_str(&escape_text(text)),
            Event::Code(code) => push_code(&mut out, code),
            Event::InlineMath(source) => {
                out.push('$');
                out.push_str(source);
                out.push('$');
            }
            Event::DisplayMath(source) => {
                out.push_str("$$");
                out.push_str(source);
                out.push_str("$$");
            }
            Event::SoftBreak => out.push('\n'),
            Event::HardBreak => out.push_str("  \n"),
            Event::Html(html) | Event::InlineHtml(html) => out.push_str(html),
            Event::FootnoteReference(label) => {
                out.push_str("[^");
                out.push_str(label);
                out.push(']');
            }
            Event::Start(Tag::Emphasis) => out.push('*'),
            Event::Start(Tag::Strong) => out.push_str("**"),
            Event::Start(Tag::Strikethrough) => out.push_str("~~"),
            Event::Start(Tag::Link {
                dest_url, title, ..
            }) => {
                links.push((dest_url, title));
                out.push('[');
            }
            Event::Start(Tag::Image {
                dest_url, title, ..
            }) => {
                links.push((dest_url, title));
                out.push_str("![");
            }
            Event::End(TagEnd::Emphasis) => out.push('*'),
            Event::End(TagEnd::Strong) => out.push_str("**"),
            Event::End(TagEnd::Strikethrough) => out.push_str("~~"),
            Event::End(TagEnd::Link) | Event::End(TagEnd::Image) => {
                out.push(']');
                push_destination(&mut out, links.pop().expect("链接关上时目标还在"));
            }
            _ => {}
        }
    }
    out
}

/// 文字里只有两样要转义：反斜杠本身，和会把后面一截变成代码的反引号。
fn escape_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == '\\' || ch == '`' {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn push_code(out: &mut String, code: &str) {
    let longest = code
        .match_indices('`')
        .map(|(at, _)| code[at..].chars().take_while(|ch| *ch == '`').count())
        .max()
        .unwrap_or(0);
    let mark = "`".repeat(longest + 1);
    // 内容以反引号开头或结尾时两边补空格，不然围栏和内容粘在一起
    let pad = code.starts_with('`') || code.ends_with('`');
    out.push_str(&mark);
    if pad {
        out.push(' ');
    }
    out.push_str(code);
    if pad {
        out.push(' ');
    }
    out.push_str(&mark);
}

fn push_destination(out: &mut String, (dest_url, title): (&str, &str)) {
    out.push('(');
    out.push_str(dest_url);
    if !title.is_empty() {
        out.push_str(" \"");
        out.push_str(title);
        out.push('"');
    }
    out.push(')');
}

// ─── 表格 ────────────────────────────────────────────────────────

/// 表格写回 GFM 源码：首行是表头，第二行是对齐，格子里的竖线转义。
fn table_source(table: &Table) -> String {
    let columns = table
        .rows
        .iter()
        .map(Vec::len)
        .max()
        .unwrap_or(0)
        .max(table.aligns.len());
    let aligns: Vec<String> = table
        .aligns
        .iter()
        .map(|align| match align {
            Alignment::None => "---".to_string(),
            Alignment::Left => ":---".to_string(),
            Alignment::Center => ":---:".to_string(),
            Alignment::Right => "---:".to_string(),
        })
        .chain(std::iter::repeat_n(
            "---".to_string(),
            columns.saturating_sub(table.aligns.len()),
        ))
        .collect();
    let mut lines = Vec::with_capacity(table.rows.len() + 1);
    lines.push(row_line(
        table.rows.first().map(Vec::as_slice).unwrap_or(&[]),
        columns,
    ));
    lines.push(row_line(&aligns, columns));
    for row in table.rows.iter().skip(1) {
        lines.push(row_line(row, columns));
    }
    lines.join("\n")
}

fn row_line(cells: &[String], columns: usize) -> String {
    let mut out = String::from("|");
    for column in 0..columns {
        out.push(' ');
        out.push_str(
            &cells
                .get(column)
                .map(|cell| cell.replace('|', "\\|"))
                .unwrap_or_default(),
        );
        out.push_str(" |");
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    /// 样例：标题、行内格式的段落、任务列表套嵌套列表、起始数不是 1 的有序列表、代码块、
    /// 公式、对齐的表格、两段的引用、警告提示块、带说明的图、文档引用、资源、分割线。
    fn sample() -> Vec<BlockNode> {
        from_markdown(SAMPLE_MARKDOWN).expect("样例解析出来过规则")
    }

    const SAMPLE_MARKDOWN: &str = concat!(
        "# 标题\n\n",
        "**粗**、`码`、[链](https://example.com)、~~删~~、$x$。\n\n",
        "- [x] 做了\n",
        "  - 嵌套\n",
        "- 没做\n\n",
        "3. 第三\n",
        "4. 第四\n\n",
        "```rust\n",
        "fn main() {}\n",
        "```\n\n",
        "$$\n",
        "E = mc^2\n",
        "$$\n\n",
        "| 左 | 右 |\n",
        "| :--- | ---: |\n",
        "| a | b |\n\n",
        "> 第一段\n",
        ">\n",
        "> 第二段\n\n",
        "> [!WARNING]\n",
        "> 先备份\n\n",
        "![架构图](wem://asset/9f2c7b04d1e6a3c85b0f7d2e4a69c1b3)\n\n",
        "[20261123090000-x7y8z9w](wem://doc/20261123090000-x7y8z9w)\n\n",
        "[file.pdf](wem://asset/9f2c7b04d1e6a3c85b0f7d2e4a69c1b3)\n\n",
        "---\n",
    );

    #[test]
    fn block_structure_lands_in_the_tree() {
        let blocks = sample();
        let types: Vec<&str> = blocks.iter().map(|node| node.block_type.as_str()).collect();
        assert_eq!(
            types,
            [
                "heading",
                "paragraph",
                "list",
                "list",
                "code_block",
                "math_block",
                "table",
                "blockquote",
                "callout",
                "image",
                "document_ref",
                "file",
                "thematic_break"
            ]
        );
        assert_eq!(blocks[0].props.get("level"), Some(&json!(1)));
        assert_eq!(
            blocks[1].content.as_deref(),
            Some("**粗**、`码`、[链](https://example.com)、~~删~~、$x$。")
        );
        let list = &blocks[2];
        assert_eq!(list.props.get("ordered"), Some(&json!(false)));
        let first = &list.children[0];
        assert_eq!(first.props.get("checked"), Some(&json!(true)));
        assert_eq!(
            first.content.as_deref(),
            Some("做了"),
            "紧凑列表项的文字是它自己的正文"
        );
        assert_eq!(first.children.len(), 1, "嵌套列表是第一项的子块");
        assert_eq!(first.children[0].block_type, "list");
        assert_eq!(list.children[1].content.as_deref(), Some("没做"));
        let ordered = &blocks[3];
        assert_eq!(ordered.props.get("ordered"), Some(&json!(true)));
        assert_eq!(ordered.props.get("start"), Some(&json!(3)));
        assert_eq!(
            blocks[4].content.as_deref(),
            Some("fn main() {}"),
            "代码的正文不以换行结尾"
        );
        assert_eq!(blocks[4].props.get("language"), Some(&json!("rust")));
        assert_eq!(blocks[5].content.as_deref(), Some("E = mc^2"));
        assert_eq!(
            blocks[6].content.as_deref(),
            Some("| 左 | 右 |\n| :--- | ---: |\n| a | b |"),
            "表头在第一行"
        );
        assert_eq!(blocks[7].children.len(), 2, "引用里的两段是两个子块");
        assert_eq!(blocks[8].props.get("emoji"), Some(&json!("⚠️")));
        assert_eq!(blocks[8].children[0].content.as_deref(), Some("先备份"));
        assert_eq!(
            blocks[9].reference.as_deref(),
            Some("9f2c7b04d1e6a3c85b0f7d2e4a69c1b3"),
            "资源地址认出 ID"
        );
        assert_eq!(blocks[9].props.get("caption"), Some(&json!("架构图")));
        assert_eq!(blocks[10].block_type, "document_ref");
        assert!(
            blocks[10].props.get("caption").is_none(),
            "链接文字就是 ID 时不记说明"
        );
        assert_eq!(blocks[11].block_type, "file");
        assert_eq!(blocks[11].props.get("caption"), Some(&json!("file.pdf")));
    }

    /// 导出再导入，结构不变：类型、正文、子块、检查过的属性都一样。
    #[test]
    fn exported_markdown_imports_back_with_the_same_structure() {
        let blocks = sample();
        let markup = to_markdown(&blocks);
        assert_eq!(
            markup,
            concat!(
                "# 标题\n\n",
                "**粗**、`码`、[链](https://example.com)、~~删~~、$x$。\n\n",
                "- [x] 做了\n",
                "  - 嵌套\n",
                "- 没做\n\n",
                "3. 第三\n",
                "4. 第四\n\n",
                "```rust\n",
                "fn main() {}\n",
                "```\n\n",
                "$$\n",
                "E = mc^2\n",
                "$$\n\n",
                "| 左 | 右 |\n",
                "| :--- | ---: |\n",
                "| a | b |\n\n",
                "> 第一段\n",
                ">\n",
                "> 第二段\n\n",
                "> [!WARNING]\n",
                "> 先备份\n\n",
                "![架构图](9f2c7b04d1e6a3c85b0f7d2e4a69c1b3)\n\n",
                "[20261123090000-x7y8z9w](wem://doc/20261123090000-x7y8z9w)\n\n",
                "[file.pdf](wem://asset/9f2c7b04d1e6a3c85b0f7d2e4a69c1b3)\n\n",
                "---",
            )
        );
        let again = from_markdown(&markup).expect("导出的 Markdown 导入回来过规则");
        assert_eq!(outline(&blocks), outline(&again));
    }

    fn outline(nodes: &[BlockNode]) -> Vec<String> {
        let mut out = Vec::new();
        for node in nodes {
            out.push(format!(
                "{} {:?} {:?} {:?} {:?}",
                node.block_type,
                node.content,
                node.reference,
                checked_props(node),
                node.children.len()
            ));
            out.extend(outline(&node.children));
        }
        out
    }

    /// 导入导出会变的属性不比：说明、有序列表的 start 缺省。
    fn checked_props(node: &BlockNode) -> Vec<(String, Value)> {
        let mut props: Vec<(String, Value)> = node
            .props
            .iter()
            .filter(|(key, _)| {
                matches!(
                    key.as_str(),
                    "level" | "ordered" | "checked" | "language" | "emoji"
                )
            })
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        props.sort_by(|a, b| a.0.cmp(&b.0));
        props
    }

    #[test]
    fn html_stays_as_inline_text_and_a_lone_backtick_is_escaped() {
        let blocks = from_markdown("<video src=\"a.mp4\"></video>\n\na `b ` c` d\n").unwrap();
        assert_eq!(blocks[0].block_type, "paragraph");
        assert_eq!(
            blocks[0].content.as_deref(),
            Some("<video src=\"a.mp4\"></video>")
        );
        assert_eq!(blocks[1].content.as_deref(), Some("a `b ` c\\` d"));
    }

    #[test]
    fn a_sole_link_that_is_not_a_wem_address_stays_a_paragraph() {
        let blocks = from_markdown("[外链](https://example.com)\n").unwrap();
        assert_eq!(blocks[0].block_type, "paragraph");
        assert_eq!(
            blocks[0].content.as_deref(),
            Some("[外链](https://example.com)")
        );
    }

    #[test]
    fn list_items_with_several_blocks_keep_the_rest_as_children() {
        let blocks =
            from_markdown("- 第一段\n\n  第二段\n\n  ```rust\n  fn f() {}\n  ```\n").unwrap();
        let item = &blocks[0].children[0];
        assert_eq!(item.content.as_deref(), Some("第一段"));
        assert_eq!(item.children.len(), 2);
        assert_eq!(item.children[0].block_type, "paragraph");
        assert_eq!(item.children[1].block_type, "code_block");
        assert_eq!(item.children[1].content.as_deref(), Some("fn f() {}"));
    }

    /// 表头单独一行、没有表体的表也认；对齐写回分隔行。
    #[test]
    fn a_table_without_a_body_keeps_its_header_and_alignment() {
        let blocks = from_markdown("| 名字 | 数量 |\n| --- | ---: |\n").unwrap();
        assert_eq!(
            blocks[0].content.as_deref(),
            Some("| 名字 | 数量 |\n| --- | ---: |")
        );
    }
}
