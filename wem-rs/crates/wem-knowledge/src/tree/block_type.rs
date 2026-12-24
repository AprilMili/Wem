//! 块的类型：一篇文档里能出现哪些块，每个类型属于哪一族，能装什么子块，现在是第几版。
//!
//! 类型在线上与文件里都以名字（snake_case 字符串）出现，不是结构体字段的
//! 类型——块树的 block_type 是 String，认不出的类型原样保留。所以这份枚举是
//! 知识库自己的词汇表，不是协议形状；wem-doc 不认类型，只把名字原样带来带去。

/// 一个父块能装什么子块。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChildRule {
    /// 不装子块。
    None,
    /// 任意块。
    Any,
    /// 只装一种。
    Only(BlockType),
}

/// 块的三族：容器装子块，叶子有正文，引用块用 ref 指向别的东西。每个类型恰好属于一族。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Container,
    Leaf,
    Reference,
}

/// 一个块类型的登记：名字、它在代码里的版本、属于哪一族、能装什么子块、正文是不是给人读的文字。
///
/// 表在 BlockType::spec，一类一行。名字、族、版本、谁能装谁、正文是不是文字都只从它来：
/// 编辑规则问它，索引抽取问它，拖拽和粘贴的落点也问它。版本不写进块实例，一块是第几版由它
/// 所在文档的格式版本定（见 migration）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockSpec {
    /// 写进文件、在线上传的都是这个名字，snake_case。
    pub name: &'static str,
    /// 这一类块在代码里的版本。第一代是 1，形状每迁一次加一。
    pub version: u32,
    /// 属于哪一族。
    pub family: Family,
    /// 能装什么子块。
    pub children: ChildRule,
    /// 正文是行内 Markdown 的文字：链接从它里面抽。代码、公式、展示块的正文是源码，不抽链接。
    pub text: bool,
}

/// 块的类型。分三族：容器、叶子、引用块。
///
/// 类型是纯枚举，类型自己的参数放在块的 props 里，所以换类型不用动属性。
///
/// 文档不在这里。文档是树的根，指向别的文档用 document_ref 块。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BlockType {
    // ─── 容器：装子块，靠嵌套表达结构 ────────────────────────────
    /// ordered 和 tight 在 props 里。
    List,
    /// checked 在 props 里，有它才是任务项。
    ListItem,
    Blockquote,
    Callout,

    // ─── 叶子：有正文，不装子块 ──────────────────────────────────
    /// content 是标题文本，level 在 props 里。
    ///
    /// 标题不是容器。它管辖哪几个块，由标题的级别序列算出来：从它到下一个级别
    /// 不比它深的标题为止。给它装子块的话，折叠一节和挪动一段内容都要搬子树。
    Heading,
    /// content 是 Markdown 表格源码，不拆成行和单元格。
    Table,
    Paragraph,
    /// content 是代码，language 在 props 里。
    CodeBlock,
    /// content 是 LaTeX。
    MathBlock,
    /// content 是源码，由前端按 renderer 画出来，图表和可交互的动画是这类。
    /// renderer 和 height 在 props 里。
    Render,
    ThematicBreak,

    // ─── 引用块：ref 字段指向别的东西 ────────────────────────────
    /// ref 是资源的哈希。
    Image,
    /// ref 是资源的哈希。
    Audio,
    /// ref 是资源的哈希。
    Video,
    /// ref 是网址。
    Iframe,
    /// ref 是被嵌入的块的 ID。
    Embed,
    /// ref 是资源的哈希。
    File,
    /// ref 是文档的 ID。
    DocumentRef,
}

/// 表里的一行：名字、版本、族、子块规则、正文是不是文字，按这个顺序给。
fn row(
    name: &'static str,
    version: u32,
    family: Family,
    children: ChildRule,
    text: bool,
) -> BlockSpec {
    BlockSpec {
        name,
        version,
        family,
        children,
        text,
    }
}

impl BlockType {
    /// 全部类型。遍历表的代码和测试都按它走。
    pub const ALL: [Self; 18] = [
        Self::Heading,
        Self::List,
        Self::ListItem,
        Self::Blockquote,
        Self::Callout,
        Self::Table,
        Self::Paragraph,
        Self::CodeBlock,
        Self::MathBlock,
        Self::Render,
        Self::ThematicBreak,
        Self::Image,
        Self::Audio,
        Self::Video,
        Self::Iframe,
        Self::Embed,
        Self::File,
        Self::DocumentRef,
    ];

    /// 这一类块的登记。
    pub fn spec(self) -> BlockSpec {
        use ChildRule::{Any, Only};
        use Family::{Container, Leaf, Reference};
        match self {
            Self::Heading => row("heading", 1, Leaf, ChildRule::None, true),
            Self::List => row("list", 1, Container, Only(Self::ListItem), false),
            Self::ListItem => row("list_item", 1, Container, Any, true),
            Self::Blockquote => row("blockquote", 1, Container, Any, false),
            Self::Callout => row("callout", 1, Container, Any, true),
            Self::Table => row("table", 1, Leaf, ChildRule::None, true),
            Self::Paragraph => row("paragraph", 1, Leaf, ChildRule::None, true),
            Self::CodeBlock => row("code_block", 1, Leaf, ChildRule::None, false),
            Self::MathBlock => row("math_block", 1, Leaf, ChildRule::None, false),
            Self::Render => row("render", 1, Leaf, ChildRule::None, false),
            Self::ThematicBreak => row("thematic_break", 1, Leaf, ChildRule::None, false),
            // 第二代去掉了 width：宽度是在屏幕上拖出来的，是呈现态，不进文件
            Self::Image => row("image", 2, Reference, ChildRule::None, false),
            Self::Audio => row("audio", 1, Reference, ChildRule::None, false),
            Self::Video => row("video", 1, Reference, ChildRule::None, false),
            Self::Iframe => row("iframe", 1, Reference, ChildRule::None, false),
            Self::Embed => row("embed", 1, Reference, ChildRule::None, false),
            Self::File => row("file", 1, Reference, ChildRule::None, false),
            Self::DocumentRef => row("document_ref", 1, Reference, ChildRule::None, false),
        }
    }

    /// 引用块的 ref 字段必须指向别的东西。
    pub fn is_reference(self) -> bool {
        self.spec().family == Family::Reference
    }

    /// 正文是行内 Markdown 的类型。链接从这些正文里抽出来建反向索引。
    /// 代码块和公式块的正文是源码，不抽链接。列表项和提示块是容器，但自己带一段文本，所以在这里。
    pub fn is_text(self) -> bool {
        self.spec().text
    }

    /// 正文进全文索引的类型：文字块加代码块。代码是源码，不抽链接，但里面的函数名、
    /// 标识符和注释要搜得到。公式块和展示块不进。
    pub fn is_searchable(self) -> bool {
        self.is_text() || self == Self::CodeBlock
    }

    /// 写进文件、在线上传的都是这个名字。
    pub fn as_str(self) -> &'static str {
        self.spec().name
    }

    pub fn from_tag(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|known| known.as_str() == s)
    }
}

#[cfg(test)]
mod tests {
    use super::{BlockType, ChildRule, Family};

    const ALL: [BlockType; 18] = BlockType::ALL;

    #[test]
    fn heading_and_table_are_leaves_not_containers() {
        for t in [BlockType::Heading, BlockType::Table] {
            assert_eq!(t.spec().family, Family::Leaf, "{t:?} 是叶子");
            assert_eq!(t.spec().children, ChildRule::None, "{t:?} 不装子块");
        }
    }

    #[test]
    fn containers_are_the_nesting_blocks() {
        for t in [
            BlockType::List,
            BlockType::ListItem,
            BlockType::Blockquote,
            BlockType::Callout,
        ] {
            assert_eq!(t.spec().family, Family::Container, "{t:?} 是容器");
            assert_ne!(t.spec().children, ChildRule::None, "{t:?} 装子块");
        }
    }

    /// 表里的子块规则：列表只装列表项，列表项、引用块和提示块装任意块，其余不装
    #[test]
    fn the_table_says_what_each_type_can_hold() {
        assert_eq!(
            BlockType::List.spec().children,
            ChildRule::Only(BlockType::ListItem)
        );
        for t in [
            BlockType::ListItem,
            BlockType::Blockquote,
            BlockType::Callout,
        ] {
            assert_eq!(t.spec().children, ChildRule::Any, "{t:?} 装任意块");
        }
        for t in [
            BlockType::Heading,
            BlockType::Table,
            BlockType::Paragraph,
            BlockType::CodeBlock,
            BlockType::MathBlock,
            BlockType::Render,
            BlockType::ThematicBreak,
            BlockType::Image,
            BlockType::Audio,
            BlockType::Video,
            BlockType::Iframe,
            BlockType::Embed,
            BlockType::File,
            BlockType::DocumentRef,
        ] {
            assert_eq!(t.spec().children, ChildRule::None, "{t:?} 不装子块");
        }
    }

    /// 引用块就是那七个用 ref 指向别处的类型，它们都不装子块
    #[test]
    fn the_reference_blocks_are_the_ones_that_point_elsewhere() {
        for t in ALL {
            let expected = matches!(
                t,
                BlockType::Image
                    | BlockType::Audio
                    | BlockType::Video
                    | BlockType::Iframe
                    | BlockType::Embed
                    | BlockType::File
                    | BlockType::DocumentRef
            );
            assert_eq!(t.is_reference(), expected, "{t:?} 是不是引用块");
            if t.is_reference() {
                assert_eq!(t.spec().family, Family::Reference, "{t:?} 属于引用块一族");
                assert_eq!(t.spec().children, ChildRule::None, "{t:?} 引用块不装子块");
            }
        }
    }

    /// 链接抽取只收文字块的正文
    #[test]
    fn only_the_text_blocks_carry_prose() {
        for t in ALL {
            let expected = matches!(
                t,
                BlockType::Heading
                    | BlockType::Table
                    | BlockType::Paragraph
                    | BlockType::ListItem
                    | BlockType::Callout
            );
            assert_eq!(t.is_text(), expected, "{t:?} 是不是文字块");
        }
    }

    /// 全文索引收文字块和代码块的正文：代码块进得去，公式块和展示块不进
    #[test]
    fn code_blocks_are_searchable_but_math_and_render_blocks_are_not() {
        for t in ALL {
            let expected = matches!(
                t,
                BlockType::Heading
                    | BlockType::Table
                    | BlockType::Paragraph
                    | BlockType::ListItem
                    | BlockType::Callout
                    | BlockType::CodeBlock
            );
            assert_eq!(t.is_searchable(), expected, "{t:?} 正文进不进全文索引");
        }
    }

    /// 展示块的正文是源码：不是文本块，全文索引和链接抽取都不收它
    #[test]
    fn a_render_block_is_a_leaf_whose_source_is_not_text() {
        assert_eq!(BlockType::Render.spec().family, Family::Leaf);
        assert!(!BlockType::Render.is_text());
        assert_eq!(BlockType::Render.as_str(), "render");
    }

    #[test]
    fn a_type_round_trips_through_its_name() {
        for t in ALL {
            assert_eq!(BlockType::from_tag(t.as_str()), Some(t));
        }
        assert_eq!(
            BlockType::from_tag("database_ref"),
            None,
            "占位的类型已经删掉"
        );
    }
}
