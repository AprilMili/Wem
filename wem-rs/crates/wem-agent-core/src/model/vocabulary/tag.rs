//! 消息级机器可读元数据，贴在工具结果块上。
//!
//! 标签回答的是「这个结果发生时什么事实成立」：工具读了一个文件、写了一个文件，
//! 事实挂在那个结果块上，不另开一张按 agent 记的表。它随消息落盘、随消息重放、
//! 随消息折叠——摘要顶替了那条消息，事实就消失；「模型看过什么」只来自有效上下文，
//! 道理就在这里。
//!
//! 住在 vocabulary 而不是 agent：ContentBlock 要用它，model 不能反过来依赖 agent。
//!
//! 三段：kind 是哪一类事实（如 file.seen），key 是事实落在哪个对象上（如归一化
//! 路径），data 是这类事实自己的形状，由约定它的一方定，内核不解释。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tag {
    pub kind: String,
    pub key: String,
    pub data: serde_json::Value,
}

impl Tag {
    pub fn new(kind: impl Into<String>, key: impl Into<String>, data: serde_json::Value) -> Self {
        Self {
            kind: kind.into(),
            key: key.into(),
            data,
        }
    }
}

/// 工具结果上「模型看过这个文件」的事实：读写工具贴、编辑守卫查、摘要器点名最近
/// 读过的文件。data 的形状由贴它的工具定（wem-agent 的 file_facts），内核不解释
pub const FILE_SEEN: &str = "file.seen";
/// 落盘产物（溢出的工具结果）被读过：按字符区间记，与工作碰过的文件分开
pub const ARTIFACT_SEEN: &str = "artifact.seen";

#[cfg(test)]
mod tests {
    use super::Tag;

    /// 落盘形状：三个字段平铺——消息记录与数据库 payload 写的就是它
    #[test]
    fn a_tag_serializes_as_three_flat_fields() {
        let tag = Tag::new(
            "file.seen",
            "l:/work/a.rs",
            serde_json::json!({ "exists": false }),
        );
        assert_eq!(
            serde_json::to_value(&tag).unwrap(),
            serde_json::json!({
                "kind": "file.seen",
                "key": "l:/work/a.rs",
                "data": { "exists": false }
            })
        );
        let back: Tag = serde_json::from_value(serde_json::json!({
            "kind": "artifact.seen",
            "key": "x",
            "data": [1, 2]
        }))
        .unwrap();
        assert_eq!(back.data, serde_json::json!([1, 2]), "data 原样往返");
    }
}
