//! 要改一个块的哪些地方。

use crate::tree::BlockProps;

/// content 和 reference 有三种情况：不给是不动，给字符串是设成它，给 None 是清掉。
/// 线上靠键出不出现分开这三种情况，线上那份形状在 wem-protocol，换算在 daemon。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct BlockChange {
    pub block_type: Option<String>,
    pub content: Option<Option<String>>,
    pub reference: Option<Option<String>>,
    pub set_props: Option<BlockProps>,
    pub remove_props: Option<Vec<String>>,
}
