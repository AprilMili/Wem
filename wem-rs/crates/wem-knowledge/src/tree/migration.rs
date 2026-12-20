//! 块按类型升级：文件里的块按文档的格式版本读出来，再按它所属类型的迁移升到现在的样子。
//!
//! 块实例不带版本号。一篇文档的格式版本说它是哪一代代码写的；每一类块在那一代是第几版，
//! 由这里的登记算出来（version_at），从那一版到现在的每一步按顺序跑一遍。
//! 没有登记迁移的类型一直没变。认不出的类型不迁：读不懂的东西原样带着走。

use crate::tree::{BlockNode, BlockType, DocTree};

/// 一步迁移：把一类块从 from 版升到 from + 1。since 是引入这一步的文档格式版本。
struct Step {
    from: u32,
    since: u32,
    run: fn(&mut BlockNode),
}

impl BlockType {
    /// 这一类块的迁移步骤，按 from 升序。表在 BlockType::spec 的 version 说现在到第几版，
    /// 测试盯住两边一致。
    fn migrations(self) -> &'static [Step] {
        match self {
            // 第二代：宽度是拖出来的呈现态，不进文件
            Self::Image => &[Step {
                from: 1,
                since: 2,
                run: drop_width,
            }],
            _ => &[],
        }
    }

    /// 这一类块在文档格式 doc_format 那一代是第几版。
    pub fn version_at(self, doc_format: u32) -> u32 {
        1 + self
            .migrations()
            .iter()
            .filter(|step| step.since <= doc_format)
            .count() as u32
    }
}

fn drop_width(block: &mut BlockNode) {
    block.props.remove("width");
}

/// 把一棵按文档格式 doc_format 读出来的树升到现在的样子。
pub fn upgrade(tree: &mut DocTree, doc_format: u32) {
    tree.for_each_block_mut(|block| {
        let Some(block_type) = BlockType::from_tag(&block.block_type) else {
            return;
        };
        let from = block_type.version_at(doc_format);
        for step in block_type.migrations() {
            if step.from >= from {
                (step.run)(block);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wemd::{canonical, parse};

    /// 表上登记的版本，和迁移步骤数对得上：第 n 版之前恰有 n - 1 步，from 依次是 1 到 n - 1
    #[test]
    fn every_version_is_one_more_than_its_migration_steps() {
        for block_type in BlockType::ALL {
            let steps = block_type.migrations();
            assert_eq!(
                block_type.spec().version,
                1 + steps.len() as u32,
                "{block_type:?} 的版本要从 1 起每步加一"
            );
            for (index, step) in steps.iter().enumerate() {
                assert_eq!(
                    step.from,
                    1 + index as u32,
                    "{block_type:?} 的第 {index} 步"
                );
            }
            assert_eq!(
                block_type.version_at(1),
                1,
                "{block_type:?} 在第一代都是第 1 版"
            );
        }
        assert_eq!(BlockType::Image.version_at(2), 2);
    }

    /// 第一代的文档：根上没有版本，图片带着 width。读进来是第二代的形状，写回去也是。
    #[test]
    fn an_image_read_from_the_first_format_loses_its_width_and_keeps_the_rest() {
        let tree = parse(
            "{\"id\":\"d1\",\"type\":\"doc\",\"title\":\"图\",\"children\":[\n  {\"id\":\"a1\",\"type\":\"image\",\"ref\":\"9f2c7b04d1e6a3c85b0f7d2e4a69c1b3\",\"width\":480,\"caption\":\"架构图\"}\n]}\n",
        )
        .unwrap();
        let image = &tree.children[0];
        assert_eq!(image.props.get("width"), None, "宽度是呈现态，迁掉");
        assert_eq!(
            image.props.get("caption"),
            Some(&serde_json::json!("架构图")),
            "说明是内容，留着"
        );
        assert_eq!(
            canonical(&tree).unwrap(),
            "{\"id\":\"d1\",\"type\":\"doc\",\"format\":2,\"title\":\"图\",\"children\":[\n  {\"id\":\"a1\",\"type\":\"image\",\"caption\":\"架构图\",\"ref\":\"9f2c7b04d1e6a3c85b0f7d2e4a69c1b3\"}\n]}\n",
            "写回去是第二代：根上带版本，width 不在"
        );
    }

    /// 已经是第二代的文档不动：第二代的代码不会写 width，真写了也是别的工具的事，原样留着。
    /// 认不出的类型也不动。
    #[test]
    fn a_document_already_in_the_current_format_and_unknown_types_are_left_alone() {
        let tree = parse(
            "{\"id\":\"d1\",\"type\":\"doc\",\"format\":2,\"title\":\"\",\"children\":[\n  {\"id\":\"a1\",\"type\":\"image\",\"ref\":\"x\",\"width\":480},\n  {\"id\":\"k1\",\"type\":\"kanban\",\"width\":480}\n]}\n",
        )
        .unwrap();
        assert_eq!(
            tree.children[0].props.get("width"),
            Some(&serde_json::json!(480))
        );
        assert_eq!(
            tree.children[1].props.get("width"),
            Some(&serde_json::json!(480))
        );

        let mut first = parse(
            "{\"id\":\"d1\",\"type\":\"doc\",\"title\":\"\",\"children\":[\n  {\"id\":\"k1\",\"type\":\"kanban\",\"width\":480}\n]}\n",
        )
        .unwrap();
        upgrade(&mut first, 1);
        assert_eq!(
            first.children[0].props.get("width"),
            Some(&serde_json::json!(480)),
            "认不出的类型不迁"
        );
    }
}
