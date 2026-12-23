//! 工具执行时刻的账上标签快照。
//!
//! 执行门在一批工具调用开始前从账（ContextManager::tagged）取一次，整批共用：
//! 同批的调用并行跑，各自现查会看到彼此结果落账前后的不同账；模型发出这批调用
//! 时看的是同一份上下文，工具的判定也该按同一份来。工具靠 find 决定做不做
//!（如编辑守卫查 file.seen），不另记状态。

use std::sync::Arc;

use crate::agent::runtime::context_manager::TaggedMessage;
use crate::model::vocabulary::Tag;

#[derive(Debug, Default, Clone)]
pub struct ContextFacts(Arc<[TaggedMessage]>);

impl ContextFacts {
    pub fn new(tagged: Vec<TaggedMessage>) -> Self {
        Self(tagged.into())
    }

    /// 按种类找标签（key 给了就再按 key 筛），按账上位置升序交回 (seq, 标签)
    pub fn find(&self, kind: &str, key: Option<&str>) -> impl Iterator<Item = (u64, &Tag)> + '_ {
        // 快照本来就小，筛一遍直接交回：借用的引用来自 self，不借闭包参数
        let mut hits = Vec::new();
        for TaggedMessage { seq, tags } in self.0.iter() {
            for tag in tags {
                if tag.kind == kind && key.is_none_or(|key| tag.key == key) {
                    hits.push((*seq, tag));
                }
            }
        }
        hits.into_iter()
    }
}

#[cfg(test)]
mod tests {
    use super::ContextFacts;
    use crate::agent::runtime::context_manager::TaggedMessage;
    use crate::model::vocabulary::Tag;

    /// find 按种类与 key 筛，位置升序；空快照什么都不命中
    #[test]
    fn find_filters_by_kind_and_key_in_seq_order() {
        let tag = |kind: &str, key: &str| Tag::new(kind, key, serde_json::json!({}));
        let facts = ContextFacts::new(vec![
            TaggedMessage {
                seq: 2,
                tags: vec![tag("file.seen", "b.rs"), tag("artifact.seen", "x")],
            },
            TaggedMessage {
                seq: 0,
                tags: vec![tag("file.seen", "a.rs")],
            },
        ]);
        assert_eq!(
            facts
                .find("file.seen", None)
                .map(|(seq, tag)| (seq, tag.key.as_str()))
                .collect::<Vec<_>>(),
            [(2, "b.rs"), (0, "a.rs")],
            "按快照里的顺序交回，不再排序"
        );
        assert_eq!(facts.find("file.seen", Some("a.rs")).count(), 1);
        assert_eq!(facts.find("artifact.seen", Some("x")).count(), 1);
        assert_eq!(facts.find("file.seen", Some("zz")).count(), 0);
        assert_eq!(ContextFacts::default().find("file.seen", None).count(), 0);
    }
}
