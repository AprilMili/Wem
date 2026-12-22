//! 块树 → 文字：同一遍历，两种形式。
//!
//! 三个块族各一份写法：容器（list、list_item、blockquote、callout）、叶子（heading、paragraph、
//! table、code_block、math_block、render、thematic_break）、引用块（image、audio、video、iframe、
//! embed、file、document_ref）。形式只决定标记怎么写：给 AI 的纯文本不留 Markdown 和 HTML 的
//! 记号，只留文字和结构；Markdown 按互操作的对照表写。
//! 两种形式都从 block_text 出，一块在两边经过的是同一份转换，差别只在标记。

use pulldown_cmark::{Event, Options, Parser};
use serde_json::Value;

use crate::tree::{BlockNode, BlockType};

// ─── 形式 ────────────────────────────────────────────────────────

/// 文字的形式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextForm {
    /// 给 AI 读的纯文本：只有文字和结构，没有标记。
    Plain,
    /// 导出、复制用的 Markdown。
    Markdown,
}

/// 提示块在 Markdown 里的类型标记和编辑器里的图标，一一对应。图标不在表里的提示块，
/// 导出时不带标记行。
pub(super) const CALLOUTS: [(&str, &str); 5] = [
    ("NOTE", "📝"),
    ("TIP", "💡"),
    ("IMPORTANT", "❗"),
    ("WARNING", "⚠️"),
    ("CAUTION", "🔴"),
];

// ─── 入口 ────────────────────────────────────────────────────────

/// 几个块写成一段文字，块之间空一行。
pub fn text(blocks: &[BlockNode], form: TextForm) -> String {
    blocks
        .iter()
        .map(|block| block_text(block, form))
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// 一块写成文字。容器连子块一起。认不出的类型按叶子处理：正文照抄。
pub fn block_text(block: &BlockNode, form: TextForm) -> String {
    match BlockType::from_tag(&block.block_type) {
        Some(BlockType::List) => list(block, form, 0),
        Some(BlockType::ListItem) => item(block, "- ", form, 0),
        Some(BlockType::Blockquote) => quote(block, None, form),
        Some(BlockType::Callout) => quote(block, callout_marker(block, form), form),
        Some(
            BlockType::Image
            | BlockType::Audio
            | BlockType::Video
            | BlockType::Iframe
            | BlockType::Embed
            | BlockType::File
            | BlockType::DocumentRef,
        ) => reference(block, form),
        _ => leaf(block, form),
    }
}

/// 一段行内 Markdown 写成文字。纯文本把标记去掉只留文字；Markdown 原样，块里存的就是它。
pub(super) fn inline(content: &str, form: TextForm) -> String {
    match form {
        TextForm::Markdown => content.to_string(),
        TextForm::Plain => strip_inline(content),
    }
}

fn content(block: &BlockNode, form: TextForm) -> String {
    inline(block.content.as_deref().unwrap_or(""), form)
}

// ─── 容器 ────────────────────────────────────────────────────────

/// 列表：每一项一行，项前带序号或圆点，嵌套的列表再缩进两格。
fn list(block: &BlockNode, form: TextForm, depth: usize) -> String {
    let ordered = block.props.get("ordered").and_then(Value::as_bool) == Some(true);
    let start = block
        .props
        .get("start")
        .and_then(Value::as_u64)
        .unwrap_or(1);
    block
        .children
        .iter()
        .enumerate()
        .map(|(index, child)| {
            let marker = if ordered {
                format!("{}. ", start + index as u64)
            } else {
                "- ".to_string()
            };
            item(child, &marker, form, depth)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// 一个列表项：标记加它自己的正文，子块各占一行，缩进两格。
fn item(block: &BlockNode, marker: &str, form: TextForm, depth: usize) -> String {
    let indent = "  ".repeat(depth);
    let check = match block.props.get("checked").and_then(Value::as_bool) {
        Some(true) => "[x] ",
        Some(false) => "[ ] ",
        None => "",
    };
    let mut lines = vec![format!("{indent}{marker}{check}{}", content(block, form))];
    for child in &block.children {
        let nested = match BlockType::from_tag(&child.block_type) {
            Some(BlockType::List) => list(child, form, depth + 1),
            Some(BlockType::ListItem) => item(child, "- ", form, depth + 1),
            _ => block_text(child, form)
                .lines()
                .map(|line| format!("{indent}  {line}"))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        if !nested.is_empty() {
            lines.push(nested);
        }
    }
    lines.join("\n")
}

/// 引用块和提示块：自己的正文一行，子块跟在后面；Markdown 里每行前面加 >。
fn quote(block: &BlockNode, marker: Option<String>, form: TextForm) -> String {
    let mut lines: Vec<String> = marker.into_iter().collect();
    if let Some(marker) = block.content.as_deref().filter(|text| !text.is_empty()) {
        lines.push(inline(marker, form));
    }
    let children = block.children.len();
    for (index, child) in block.children.iter().enumerate() {
        let text = block_text(child, form);
        if text.is_empty() {
            continue;
        }
        lines.extend(text.lines().map(str::to_string));
        if index + 1 < children {
            lines.push(String::new());
        }
    }
    match form {
        TextForm::Plain => lines.join("\n"),
        TextForm::Markdown => lines
            .iter()
            .map(|line| {
                if line.is_empty() {
                    ">".to_string()
                } else {
                    format!("> {line}")
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
    }
}

/// 提示块的类型标记行：图标在对照表里才有。
fn callout_marker(block: &BlockNode, form: TextForm) -> Option<String> {
    if form == TextForm::Plain {
        return None;
    }
    let emoji = block.props.get("emoji").and_then(Value::as_str)?;
    let (name, _) = CALLOUTS.iter().find(|(_, icon)| *icon == emoji)?;
    Some(format!("[!{name}]"))
}

// ─── 叶子 ────────────────────────────────────────────────────────

fn leaf(block: &BlockNode, form: TextForm) -> String {
    let source = block.content.as_deref().unwrap_or("");
    match BlockType::from_tag(&block.block_type) {
        Some(BlockType::Heading) => match form {
            TextForm::Plain => content(block, form),
            TextForm::Markdown => format!(
                "{} {}",
                "#".repeat(heading_level(block)),
                content(block, form)
            ),
        },
        Some(BlockType::CodeBlock) => match form {
            TextForm::Plain => source.to_string(),
            TextForm::Markdown => fence(source, text_prop(block, "language").as_deref()),
        },
        Some(BlockType::MathBlock) => match form {
            TextForm::Plain => source.to_string(),
            TextForm::Markdown => format!("$$\n{source}\n$$"),
        },
        Some(BlockType::Render) => match form {
            TextForm::Plain => source.to_string(),
            TextForm::Markdown => fence(source, text_prop(block, "renderer").as_deref()),
        },
        Some(BlockType::ThematicBreak) => match form {
            TextForm::Plain => String::new(),
            TextForm::Markdown => "---".to_string(),
        },
        _ => content(block, form),
    }
}

fn heading_level(block: &BlockNode) -> usize {
    block
        .props
        .get("level")
        .and_then(Value::as_u64)
        .filter(|level| (1..=6).contains(level))
        .unwrap_or(1) as usize
}

fn text_prop<'a>(block: &'a BlockNode, key: &str) -> Option<String> {
    block
        .props
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// 围栏代码块。正文里自己带反引号时用更长的围栏，不然写回去会被提前闭合。
fn fence(source: &str, language: Option<&str>) -> String {
    let longest = source
        .match_indices('`')
        .map(|(at, _)| source[at..].chars().take_while(|ch| *ch == '`').count())
        .max()
        .unwrap_or(0);
    let mark = "`".repeat(longest.max(2) + 1);
    // 正文以换行结尾时围栏另起一行就够，不再补一个空行
    let separator = if source.ends_with('\n') { "" } else { "\n" };
    match language {
        Some(language) => format!("{mark}{language}\n{source}{separator}{mark}"),
        None => format!("{mark}\n{source}{separator}{mark}"),
    }
}

// ─── 引用块 ──────────────────────────────────────────────────────

fn reference(block: &BlockNode, form: TextForm) -> String {
    let target = block.reference.as_deref().unwrap_or("");
    let caption = text_prop(block, "caption").unwrap_or_default();
    let label = if caption.is_empty() {
        target
    } else {
        caption.as_str()
    };
    match (BlockType::from_tag(&block.block_type), form) {
        (Some(BlockType::Image), TextForm::Plain) => label.to_string(),
        (Some(BlockType::Image), TextForm::Markdown) => format!("![{caption}]({target})"),
        (Some(BlockType::Audio), TextForm::Plain) => target.to_string(),
        (Some(BlockType::Audio), TextForm::Markdown) => {
            format!("<audio src=\"{target}\"></audio>")
        }
        (Some(BlockType::Video), TextForm::Plain) => target.to_string(),
        (Some(BlockType::Video), TextForm::Markdown) => {
            format!("<video src=\"{target}\"></video>")
        }
        (Some(BlockType::Iframe), TextForm::Plain) => target.to_string(),
        (Some(BlockType::Iframe), TextForm::Markdown) => {
            format!("<iframe src=\"{target}\"></iframe>")
        }
        (Some(_), TextForm::Plain) => label.to_string(),
        (Some(kind), TextForm::Markdown) => format!("[{label}]({})", link_target(kind, target)),
        (None, _) => String::new(),
    }
}

/// 引用块指向的东西在 Markdown 里的地址，用 wem 协议：导入时按它认回原来的类型。
pub(super) fn link_target(kind: BlockType, target: &str) -> String {
    let scheme = match kind {
        BlockType::DocumentRef => "doc",
        BlockType::Embed => "block",
        BlockType::File => "asset",
        _ => "asset",
    };
    format!("wem://{scheme}/{target}")
}

// ─── 行内 ────────────────────────────────────────────────────────

/// 行内 Markdown 只留文字：粗体、斜体、链接、图片、代码、公式的记号都去掉，标签不出现。
/// 编辑器自己的 ==高亮== 和 ++下划线++ 不是 CommonMark，按分隔符成对去掉。
fn strip_inline(markup: &str) -> String {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_MATH | Options::ENABLE_GFM;
    let mut text = String::new();
    for event in Parser::new_ext(markup, options) {
        match event {
            Event::Text(value) | Event::Code(value) => text.push_str(&value),
            Event::InlineMath(value) | Event::DisplayMath(value) => text.push_str(&value),
            Event::SoftBreak | Event::HardBreak => text.push('\n'),
            _ => {}
        }
    }
    let text = strip_delimiters(&text, "==");
    strip_delimiters(&text, "++")
}

/// 成对的分隔符是记号，去掉；落单的是文字，留着。
fn strip_delimiters(text: &str, delimiter: &str) -> String {
    let marks: Vec<usize> = text.match_indices(delimiter).map(|(at, _)| at).collect();
    let paired = marks.len() / 2 * 2;
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for at in marks.iter().take(paired) {
        out.push_str(&text[cursor..*at]);
        cursor = at + delimiter.len();
    }
    out.push_str(&text[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(block_type: &str, content: Option<&str>, props: serde_json::Value) -> BlockNode {
        BlockNode {
            id: block_type.to_string(),
            block_type: block_type.to_string(),
            content: content.map(str::to_string),
            reference: None,
            props: serde_json::from_value(props).unwrap(),
            children: Vec::new(),
        }
    }

    #[test]
    fn inline_markup_is_kept_in_markdown_and_stripped_in_plain_text() {
        let paragraph = node(
            "paragraph",
            Some("**粗**、`码`、[链](https://example.com)、~~删~~、==高亮==、++下划线++、$x$"),
            serde_json::json!({}),
        );
        assert_eq!(
            inline(paragraph.content.as_deref().unwrap(), TextForm::Markdown),
            "**粗**、`码`、[链](https://example.com)、~~删~~、==高亮==、++下划线++、$x$"
        );
        assert_eq!(
            content(&paragraph, TextForm::Plain),
            "粗、码、链、删、高亮、下划线、x"
        );
    }

    #[test]
    fn a_lone_delimiter_is_text_not_a_marker() {
        assert_eq!(strip_delimiters("a == b == c", "=="), "a  b  c");
        assert_eq!(strip_delimiters("a == b", "=="), "a == b");
    }

    #[test]
    fn code_fences_grow_past_the_backticks_inside() {
        assert_eq!(
            fence("let x = 1;", Some("rust")),
            "```rust\nlet x = 1;\n```"
        );
        assert_eq!(fence("a ``` b", None), "````\na ``` b\n````");
        assert_eq!(
            fence("a\n", None),
            "```\na\n```",
            "正文以换行结尾时不补空行"
        );
    }
}
