//! 文档对象：块的树、块 ID 到位置的映射、文档属性、附件、认不出的部分；以及按 ID 或
//! 按位置取块、取子树。
//!
//! 只有读取，没有改动：怎么改一棵树是 wem-knowledge 的 editing 的事，这里不另带一套

use std::collections::{BTreeMap, HashMap};

use serde_json::{Map, Value};

use crate::archive::ArchiveEntry;
use crate::asset::{Asset, AssetId};
use crate::block::{Block, Blocks};
use crate::body::FORMAT;

// ─── 认不出的部分 ─────────────────────────────────────────────────

/// 包里有、我们不认识、写回时必须原样带回去的东西。
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Unrecognized {
    /// 清单上多出来的键。
    pub manifest_keys: Map<String, Value>,
    /// 不是清单、正文、资源的 zip 条目。
    pub entries: Vec<ArchiveEntry>,
}

// ─── 文档 ─────────────────────────────────────────────────────────

/// 块按文件里的容器结构存放：顶层块各带自己的子树。块 ID 到位置的映射在构造时建一次，
/// 之后按 ID 取块是常数时间，改一块只沿它的位置走一遍，不重新解析整篇。
///
/// 位置是从顶层开始的一串下标，每一步是块在该层兄弟里的下标；它由树的结构唯一确定，
/// 和文件里的嵌套一一对应。
///
/// 位置表必须和树同步，所以字段私有：树只能由 parse 或 new 建，建好之后不再变。
#[derive(Debug)]
pub struct Document {
    id: String,
    title: String,
    props: Map<String, Value>,
    blocks: Vec<Block>,
    /// 块 ID → 位置。和 blocks 一起建、一起变。
    index: HashMap<String, Vec<usize>>,
    assets: BTreeMap<AssetId, Asset>,
    unrecognized: Unrecognized,
    /// 这一篇按哪一代格式写的。读出来的带着文件里的版本，新建的是最新的一代。
    /// 升级不在这里做：块按类型迁移是知识库的事（wem-knowledge 的 tree::migration）。
    pub(crate) format: u32,
}

/// 文档等价看内容：块树、属性、附件、认不出的部分、格式版本。位置表由块树推出来，不比。
impl PartialEq for Document {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.title == other.title
            && self.props == other.props
            && self.blocks == other.blocks
            && self.assets == other.assets
            && self.unrecognized == other.unrecognized
            && self.format == other.format
    }
}

impl Document {
    /// 用零件拼一篇文档：写路径用，读路径走 parse。
    ///
    /// 位置表在这里建。调用方保证每个块的 ID 非空且互不
    /// 相同——拼坏的树写出去，别人读不回来。
    pub fn new(
        id: String,
        title: String,
        props: Map<String, Value>,
        blocks: Vec<Block>,
        assets: BTreeMap<AssetId, Asset>,
        unrecognized: Unrecognized,
    ) -> Self {
        let index = positions(&blocks);
        Self {
            id,
            title,
            props,
            blocks,
            index,
            assets,
            unrecognized,
            format: FORMAT,
        }
    }

    // ─── 文档属性 ─────────────────────────────────────────────

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// 文档属性：根块上除 id、title、children 之外的键。
    pub fn props(&self) -> &Map<String, Value> {
        &self.props
    }

    /// 顶层块，文件里的顺序。
    pub fn blocks(&self) -> &[Block] {
        &self.blocks
    }

    pub fn assets(&self) -> &BTreeMap<AssetId, Asset> {
        &self.assets
    }

    pub fn asset(&self, id: &AssetId) -> Option<&Asset> {
        self.assets.get(id)
    }

    pub fn unrecognized(&self) -> &Unrecognized {
        &self.unrecognized
    }

    /// 这一篇按哪一代格式写的。
    pub fn format(&self) -> u32 {
        self.format
    }

    // ─── 查询 ─────────────────────────────────────────────────

    /// 按 ID 取块：先查位置表（常数时间），再沿位置走下去（长度是树的深度）。
    pub fn block(&self, id: &str) -> Option<&Block> {
        self.block_at(self.position(id)?)
    }

    /// 块的位置。
    pub fn position(&self, id: &str) -> Option<&[usize]> {
        self.index.get(id).map(Vec::as_slice)
    }

    /// 按位置取块。位置由 position 给出。
    pub fn block_at(&self, position: &[usize]) -> Option<&Block> {
        let (last, prefix) = position.split_last()?;
        let mut siblings = self.blocks.as_slice();
        for step in prefix {
            siblings = siblings.get(*step)?.children.as_slice();
        }
        siblings.get(*last)
    }

    /// 全篇的块，前序遍历：父块在子块前面，兄弟按文件里的顺序。
    pub fn iter(&self) -> Blocks<'_> {
        Blocks::new(&self.blocks)
    }

    /// 取一棵子树，含这一块自己。
    pub fn subtree(&self, id: &str) -> Option<Blocks<'_>> {
        Some(Blocks::new(std::slice::from_ref(self.block(id)?)))
    }
}

/// 块 ID 到位置的表。同一个 ID 出现两次时后一次覆盖，但这种文件在 parse 就被拒绝了。
fn positions(blocks: &[Block]) -> HashMap<String, Vec<usize>> {
    fn walk(blocks: &[Block], path: &mut Vec<usize>, map: &mut HashMap<String, Vec<usize>>) {
        for (index, block) in blocks.iter().enumerate() {
            path.push(index);
            map.insert(block.id.clone(), path.clone());
            walk(&block.children, path, map);
            path.pop();
        }
    }

    let mut map = HashMap::new();
    walk(blocks, &mut Vec::new(), &mut map);
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{NESTED, document};

    #[test]
    fn a_block_is_found_by_its_id_and_by_its_position() {
        let document = document(NESTED);
        for (id, position) in [
            ("p0", vec![0]),
            ("l1", vec![1]),
            ("i1", vec![1, 0]),
            ("i2", vec![1, 1]),
            ("p2", vec![1, 1, 0]),
            ("p3", vec![2]),
        ] {
            assert_eq!(
                document.position(id),
                Some(position.as_slice()),
                "{id} 的位置"
            );
            assert_eq!(
                document.block_at(&position).map(|block| block.id.as_str()),
                Some(id)
            );
            assert_eq!(document.block(id).map(|block| block.id.as_str()), Some(id));
        }
        assert_eq!(document.position("nope"), None);
        assert_eq!(document.block("nope"), None);
        assert_eq!(document.block_at(&[9]), None);
        assert_eq!(document.block_at(&[]), None);
    }

    #[test]
    fn a_subtree_yields_its_own_blocks_with_the_parent_first() {
        let document = document(NESTED);
        let subtree: Vec<&str> = document
            .subtree("l1")
            .expect("列表在文档里")
            .map(|block| block.id.as_str())
            .collect();
        assert_eq!(subtree, vec!["l1", "i1", "i2", "p2"]);
        let all: Vec<&str> = document.iter().map(|block| block.id.as_str()).collect();
        assert_eq!(all, vec!["p0", "l1", "i1", "i2", "p2", "p3"]);
        assert!(document.subtree("nope").is_none());
    }

    #[test]
    fn the_title_and_the_root_props_come_from_the_root_block() {
        let document = document(NESTED);
        assert_eq!(document.id(), "d1");
        assert_eq!(document.title(), "笔记");
        assert!(document.props().is_empty(), "根上只有 title");
    }

    #[test]
    fn an_asset_is_found_by_its_id() {
        let document = document(NESTED);
        assert!(document.assets().is_empty());
        assert_eq!(
            document.asset(&AssetId::from_hex(&"0".repeat(32)).expect("是 32 个十六进制字符")),
            None
        );
    }
}
