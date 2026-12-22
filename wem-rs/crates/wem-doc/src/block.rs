//! 一个块：ID、类型名、正文、引用、属性、子块；以及按文档顺序走一棵子树。
//!
//! 类型名就是文件里的那段文字。这一层不认哪些类型是已知的：别的版本加的类型、别的工具
//! 写进来的类型，读进来是什么名字，写回去还是什么名字。

use serde::Deserialize;
use serde_json::{Map, Value};

/// 文件里根块的类型名。根块不算块，类型是格式的常数，不占字段。
pub(super) const ROOT_KIND: &str = "doc";

/// 文件里属性平铺在块上：类型相关的键（标题的 level、代码的 language）和读不懂的键
/// 一样收进 props，写回时再平铺出去。认不出的字段和认不出的类型都原样带着走——别的
/// 版本、别的工具写进来的东西不会因为读一遍就丢。
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Block {
    /// 块 ID。一篇文档里唯一，稳定：保存、重开、搬目录之后还是它。
    pub id: String,
    /// 类型名，snake_case，原样留着。
    #[serde(rename = "type")]
    pub block_type: String,
    /// 正文。文本块是行内 Markdown，代码块、展示块是源码。
    #[serde(default)]
    pub content: Option<String>,
    /// 指向资源哈希、别的块或别的文档。
    #[serde(rename = "ref", default)]
    pub reference: Option<String>,
    /// 类型相关的属性，连同读不懂的键。
    #[serde(flatten)]
    pub props: Map<String, Value>,
    #[serde(default)]
    pub children: Vec<Block>,
}

/// 前序遍历一组块：父块排在子块前面，兄弟之间按文件里的顺序。
pub struct Blocks<'a> {
    stack: Vec<&'a Block>,
}

impl<'a> Blocks<'a> {
    pub(super) fn new(blocks: &'a [Block]) -> Self {
        Self {
            stack: blocks.iter().rev().collect(),
        }
    }
}

impl<'a> Iterator for Blocks<'a> {
    type Item = &'a Block;

    fn next(&mut self) -> Option<&'a Block> {
        let block = self.stack.pop()?;
        self.stack.extend(block.children.iter().rev());
        Some(block)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(json: &str) -> Block {
        serde_json::from_str(json).expect("测试里的块 JSON 是合法的")
    }

    /// 类型名原样留着：别的版本加的类型、别的工具写的类型都不改
    #[test]
    fn a_type_name_is_kept_as_it_was_written() {
        assert_eq!(
            block(r#"{"id":"b","type":"code_block"}"#).block_type,
            "code_block"
        );
        assert_eq!(block(r#"{"id":"b","type":"kanban"}"#).block_type, "kanban");
    }

    #[test]
    fn keys_we_do_not_know_land_in_the_props_of_their_block() {
        let block =
            block(r#"{"id":"b","type":"heading","content":"一节","level":2,"x-note":{"a":1}}"#);
        assert_eq!(block.content.as_deref(), Some("一节"));
        assert_eq!(block.props.get("level"), Some(&serde_json::json!(2)));
        assert_eq!(
            block.props.get("x-note"),
            Some(&serde_json::json!({"a": 1}))
        );
    }

    /// level 写成字符串或者过头的数，这一层照原样收着：级别合不合规是知识库的规则
    #[test]
    fn a_level_that_is_not_a_usable_number_stays_as_it_was_written() {
        assert_eq!(
            block(r#"{"id":"b","type":"heading","level":"2"}"#)
                .props
                .get("level"),
            Some(&serde_json::json!("2"))
        );
        assert_eq!(
            block(r#"{"id":"b","type":"heading","level":900}"#)
                .props
                .get("level"),
            Some(&serde_json::json!(900))
        );
    }

    #[test]
    fn the_walk_puts_a_parent_before_its_children() {
        let parent = block(
            r#"{"id":"l","type":"list","children":[{"id":"a","type":"list_item","children":[{"id":"deep","type":"paragraph"}]},{"id":"b","type":"list_item"}]}"#,
        );
        let ids: Vec<&str> = Blocks::new(std::slice::from_ref(&parent))
            .map(|block| block.id.as_str())
            .collect();
        assert_eq!(ids, vec!["l", "a", "deep", "b"]);
    }
}
