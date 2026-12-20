//! 块的类型：一篇文档里能出现哪些块，每个类型属于哪一族，能装什么子块，现在是第几版。
//!
//! 类型在线上与文件里都以名字（snake_case 字符串）出现，不是结构体字段的
//! 类型——块树的 block_type 是 String，认不出的类型原样保留。所以这份枚举是
//! 知识库自己的词汇表，不是协议形状。

use serde::{Deserialize, Serialize};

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

impl ChildRule {
    fn allows(self, child: BlockType) -> bool {
        match self {
            Self::None => false,
            Self::Any => true,
            Self::Only(only) => only == child,
        }
    }
}

/// 一个块类型的登记：它在代码里的版本，和它能装什么子块。
///
/// 表在 BlockType::spec，一类一行。谁能装谁只从它来：编辑规则问它，拖拽和粘贴的落点
/// 也问它。版本不写进块实例，一块是第几版由它所在文档的格式版本定（见 migration）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockSpec {
    /// 这一类块在代码里的版本。第一代是 1，形状每迁一次加一。
    pub version: u32,
    /// 能装什么子块。
    pub children: ChildRule,
}

/// 块的类型。分三族：容器、叶子、引用块。
///
/// 类型是纯枚举，类型自己的参数放在块的 props 里，所以换类型不用动属性。
///
/// 文档不在这里。文档是树的根，指向别的文档用 document_ref 块。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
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
        match self {
            Self::List => BlockSpec {
                version: 1,
                children: ChildRule::Only(Self::ListItem),
            },
            Self::ListItem | Self::Blockquote | Self::Callout => BlockSpec {
                version: 1,
                children: ChildRule::Any,
            },
            // 第二代去掉了 width：宽度是在屏幕上拖出来的，是呈现态，不进文件
            Self::Image => BlockSpec {
                version: 2,
                children: ChildRule::None,
            },
            Self::Heading
            | Self::Table
            | Self::Paragraph
            | Self::CodeBlock
            | Self::MathBlock
            | Self::Render
            | Self::ThematicBreak
            | Self::Audio
            | Self::Video
            | Self::Iframe
            | Self::Embed
            | Self::File
            | Self::DocumentRef => BlockSpec {
                version: 1,
                children: ChildRule::None,
            },
        }
    }

    /// parent 能不能装 child。parent 为空是文档根，文档根装任意块。
    pub fn can_hold(parent: Option<Self>, child: Self) -> bool {
        parent.is_none_or(|parent| parent.spec().children.allows(child))
    }

    /// 哪些块类型能装它。文档根不算块，但也能装它。
    pub fn parents(self) -> impl Iterator<Item = Self> {
        Self::ALL
            .into_iter()
            .filter(move |parent| parent.spec().children.allows(self))
    }

    /// 容器能装子块，自己没有正文。
    pub fn is_structural(self) -> bool {
        self.spec().children != ChildRule::None
    }

    /// 叶子有正文，不装子块。标题和表格也在这一族，理由见它们的说明。
    pub fn is_leaf(self) -> bool {
        matches!(
            self,
            Self::Heading
                | Self::Table
                | Self::Paragraph
                | Self::CodeBlock
                | Self::MathBlock
                | Self::Render
                | Self::ThematicBreak
        )
    }

    /// 引用块的 ref 字段必须指向别的东西。
    pub fn is_reference(self) -> bool {
        matches!(
            self,
            Self::Image
                | Self::Audio
                | Self::Video
                | Self::Iframe
                | Self::Embed
                | Self::File
                | Self::DocumentRef
        )
    }

    /// 正文是行内 Markdown 的类型。链接从这些正文里抽出来建反向索引，
    /// 全文检索也只收这些。代码块和公式块的正文是源码，不进。
    /// 列表项和提示块是容器，但自己带一段文本，所以在这里。
    pub fn is_text(self) -> bool {
        matches!(
            self,
            Self::Heading | Self::Table | Self::Paragraph | Self::ListItem | Self::Callout
        )
    }

    /// 写进文件、在线上传的都是这个名字。
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Heading => "heading",
            Self::List => "list",
            Self::ListItem => "list_item",
            Self::Blockquote => "blockquote",
            Self::Callout => "callout",
            Self::Table => "table",
            Self::Paragraph => "paragraph",
            Self::CodeBlock => "code_block",
            Self::MathBlock => "math_block",
            Self::Render => "render",
            Self::ThematicBreak => "thematic_break",
            Self::Image => "image",
            Self::Audio => "audio",
            Self::Video => "video",
            Self::Iframe => "iframe",
            Self::Embed => "embed",
            Self::File => "file",
            Self::DocumentRef => "document_ref",
        }
    }

    pub fn from_tag(s: &str) -> Option<Self> {
        serde_json::from_str(&format!("\"{s}\"")).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::{BlockType, ChildRule};

    const ALL: [BlockType; 18] = BlockType::ALL;

    /// 每个类型恰好落进一族。有类型两族都不进，前端按族分派渲染时就会漏掉它
    #[test]
    fn every_type_belongs_to_exactly_one_family() {
        for t in ALL {
            let families = [t.is_structural(), t.is_leaf(), t.is_reference()]
                .into_iter()
                .filter(|hit| *hit)
                .count();
            assert_eq!(families, 1, "{t:?} 必须且只能属于一族");
        }
    }

    #[test]
    fn heading_and_table_are_leaves_not_containers() {
        for t in [BlockType::Heading, BlockType::Table] {
            assert!(t.is_leaf(), "{t:?} 是叶子");
            assert!(!t.is_structural(), "{t:?} 不是容器");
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
            assert!(t.is_structural(), "{t:?} 是容器");
            assert!(!t.is_leaf(), "{t:?} 不是叶子");
        }
    }

    /// 展示块的正文是源码：不是文本块，全文索引和链接抽取都不收它
    #[test]
    fn a_render_block_is_a_leaf_whose_source_is_not_text() {
        assert!(BlockType::Render.is_leaf());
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

    /// 表是唯一来源：can_hold 的每一对答案都等于表里那一行；parents 是同一张表从另一头读
    #[test]
    fn holding_is_decided_by_the_table_from_both_ends() {
        for parent in ALL {
            assert!(BlockType::can_hold(None, parent), "文档根装 {parent:?}");
            for child in ALL {
                assert_eq!(
                    BlockType::can_hold(Some(parent), child),
                    parent.spec().children.allows(child),
                    "{parent:?} 装 {child:?}"
                );
                assert_eq!(
                    BlockType::can_hold(Some(parent), child),
                    child.parents().any(|p| p == parent),
                    "{child:?} 的父类型里有 {parent:?}，当且仅当 {parent:?} 装它"
                );
            }
        }
        assert_eq!(
            BlockType::ListItem.parents().collect::<Vec<_>>(),
            vec![
                BlockType::List,
                BlockType::ListItem,
                BlockType::Blockquote,
                BlockType::Callout
            ],
            "列表项能进列表，也能进装任意块的容器"
        );
        assert_eq!(
            BlockType::Paragraph.parents().collect::<Vec<_>>(),
            vec![
                BlockType::ListItem,
                BlockType::Blockquote,
                BlockType::Callout
            ],
            "段落进不了列表"
        );
        assert!(
            BlockType::List.parents().any(|p| p == BlockType::ListItem),
            "列表能装在列表项下面：嵌套列表"
        );
    }

    #[test]
    fn structural_is_what_the_table_says_holds_children() {
        for t in ALL {
            assert_eq!(
                t.is_structural(),
                t.spec().children != ChildRule::None,
                "{t:?} 是不是容器，看表"
            );
        }
    }
}
