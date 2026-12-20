//! 块树 → 给 AI 读的纯文本。和 Markdown 导出走同一个遍历（text），只是不留标记。
//!
//! AI 读文档要的是文字和结构：标题就是它的文字，列表还是一行一项，引用里的内容照抄，
//! 代码和公式留源码，图片留说明。标记符号（#、>、围栏、链接语法、HTML 标签）一概不留，
//! 行内的粗体、链接也只剩文字。

use super::text::{TextForm, block_text, text};
use crate::tree::BlockNode;

/// 几个块写成给 AI 读的纯文本，块之间空一行。
pub fn plain_text(blocks: &[BlockNode]) -> String {
    text(blocks, TextForm::Plain)
}

/// 一块写成纯文本，容器连子块一起。
pub fn block_plain_text(block: &BlockNode) -> String {
    block_text(block, TextForm::Plain)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transform::{block_to_markdown, to_markdown};
    use crate::wemd::parse;

    fn sample() -> Vec<BlockNode> {
        parse(concat!(
            "{\"id\":\"d1\",\"type\":\"doc\",\"format\":2,\"title\":\"发布前检查\",\"children\":[\n",
            "  {\"id\":\"h1\",\"type\":\"heading\",\"content\":\"发布前**检查**\",\"level\":2},\n",
            "  {\"id\":\"l1\",\"type\":\"list\",\"ordered\":true,\"children\":[\n",
            "    {\"id\":\"i1\",\"type\":\"list_item\",\"content\":\"打包\",\"children\":[\n",
            "      {\"id\":\"l2\",\"type\":\"list\",\"ordered\":true,\"children\":[\n",
            "        {\"id\":\"i2\",\"type\":\"list_item\",\"content\":\"检查版本号\"}\n",
            "      ]}\n",
            "    ]},\n",
            "    {\"id\":\"i3\",\"type\":\"list_item\",\"content\":\"写更新说明\"}\n",
            "  ]},\n",
            "  {\"id\":\"c1\",\"type\":\"code_block\",\"content\":\"cargo test --workspace\",\"language\":\"rust\"},\n",
            "  {\"id\":\"a1\",\"type\":\"image\",\"ref\":\"9f2c7b04d1e6a3c85b0f7d2e4a69c1b3\",\"caption\":\"架构图\"},\n",
            "  {\"id\":\"q1\",\"type\":\"blockquote\",\"children\":[\n",
            "    {\"id\":\"p1\",\"type\":\"paragraph\",\"content\":\"先跑一遍测试。\"}\n",
            "  ]},\n",
            "  {\"id\":\"t1\",\"type\":\"thematic_break\"}\n",
            "]}\n",
        ))
        .unwrap()
        .children
    }

    /// 同一块在 AI 投影和 Markdown 导出里经过的是同一个函数：整篇的文字都是逐块的文字用
    /// 空行接起来的，两种形式都这样拼，差别只在每块的标记。
    #[test]
    fn the_ai_projection_and_the_markdown_export_come_from_the_same_block_function() {
        let blocks = sample();
        let joined = |form: TextForm| {
            blocks
                .iter()
                .map(|block| block_text(block, form))
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        };
        assert_eq!(plain_text(&blocks), joined(TextForm::Plain));
        assert_eq!(to_markdown(&blocks), joined(TextForm::Markdown));
    }

    #[test]
    fn plain_text_keeps_words_and_structure_and_drops_every_marker() {
        let blocks = sample();
        assert_eq!(
            plain_text(&blocks),
            concat!(
                "发布前检查\n",
                "\n",
                "1. 打包\n",
                "  1. 检查版本号\n",
                "2. 写更新说明\n",
                "\n",
                "cargo test --workspace\n",
                "\n",
                "架构图\n",
                "\n",
                "先跑一遍测试。",
            ),
            "标题只剩文字，列表留序号和缩进，引用去掉 >，图片留说明，分割线什么都不留"
        );
        assert_eq!(block_plain_text(&blocks[0]), "发布前检查");
        assert_eq!(block_plain_text(&blocks[5]), "", "分割线没有文字");
    }

    #[test]
    fn markdown_export_carries_the_markers_the_import_reads_back() {
        let blocks = sample();
        assert_eq!(
            to_markdown(&blocks),
            concat!(
                "## 发布前**检查**\n",
                "\n",
                "1. 打包\n",
                "  1. 检查版本号\n",
                "2. 写更新说明\n",
                "\n",
                "```rust\n",
                "cargo test --workspace\n",
                "```\n",
                "\n",
                "![架构图](9f2c7b04d1e6a3c85b0f7d2e4a69c1b3)\n",
                "\n",
                "> 先跑一遍测试。\n",
                "\n",
                "---",
            )
        );
        assert_eq!(
            block_to_markdown(&blocks[3]),
            "![架构图](9f2c7b04d1e6a3c85b0f7d2e4a69c1b3)"
        );
    }
}
