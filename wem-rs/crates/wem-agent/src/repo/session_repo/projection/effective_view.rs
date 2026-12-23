//! 有效视图：按 seq 重放消息与历史操作，得到模型上下文

use wem_db::{RepoError, SessionStore};

use crate::agent::message::AgentMessage;
use crate::agent::storage::history::{HistoryAction, HistoryActionEntry};

use super::log::{LoadedMessage, load_actions, load_messages, load_messages_after};

/// 折叠派生消息视图（全会话视角）：按 seq 顺序应用 AgentMessage / 压缩边界 /
/// 清空边界 / 对话回退，得到「当前有效」的消息窗口。tool 配对不变量由
/// 写入侧保证（boundary 只落在配对完整边界）。重放产物喂给 ContextManager。
///
/// 从折叠下界起读（见 fold_start）：下界之前的原始行已被折叠掉，全量折叠的结果里
/// 不会有它们，读进来只是白读
pub fn effective_messages(
    store: &dyn SessionStore,
    agent_id: &str,
) -> Result<Vec<AgentMessage>, RepoError> {
    let actions = load_actions(store, agent_id)?;
    let rows = load_messages_after(store, agent_id, fold_start(&actions))?;
    Ok(fold_messages(&rows, &actions))
}

/// 模型视图从哪条之后读起：返回 seq，装载只读 seq 比它大的行（-1 = 从头读）。
///
/// 压缩只发生在内存视图上：Compact 记着「折到哪条」，被折掉的原始历史模型永远
/// 看不到。从第 1 条读起，读进来的正是这批作废数据，然后还得再折叠一遍——同一件
/// 事每次重建都重做，长会话里作废的部分往往还是大头。
///
/// 下界顺着历史操作算，不能只看最后一次压缩。每一步之后记下当时的水位（最早的
/// 可能可见位置）：压缩取「边界之后」与「摘要」里靠前的，清空取清空点之后；回退
/// 是「截到目标处，再接上回退点之后的消息」，目标处当时的视图会整个回来——所以
/// 取「目标时刻的水位」与「回退点」里靠前的。压缩之后回退到边界之前，水位就跟着
/// 退回去。没有回退时，它就是最后一次压缩的边界。
///
/// 不变量：全量折叠的结果里不会有 seq 不大于水位的行。依据是每种操作之后可见
/// 的行都落在水位之后（压缩只留边界之后的行与摘要；清空之后只有清空点之后的行；
/// 回退之后是目标时刻的视图加回退点之后的行），而操作之间新推进来的行又都排在
/// 刚触发它的那一行之后。下界装载因此与全量装载折叠出同一份视图
///
/// 这份等价以行没有损坏为前提：下界之前的坏行（反序列化失败、被跳过的行）不再
/// 被读到，锚在它上面的历史操作会改在开头触发；压缩摘要本身是坏行时，水位会
/// 多裁掉一段。那是库已损坏的场景，这里不兜
pub(crate) fn fold_start(actions: &[HistoryActionEntry]) -> i64 {
    let mut after = -1;
    // 每一步之后的水位，按 at_seq 记：回退要查「目标时刻」的那一个
    let mut levels: Vec<(i64, i64)> = Vec::with_capacity(actions.len());
    for HistoryActionEntry { at_seq, action, .. } in actions {
        after = match action {
            HistoryAction::Compact {
                summary_seq,
                replaced_through_seq,
            } => (*summary_seq - 1).min(after.max(*replaced_through_seq)),
            HistoryAction::Clear => after.max(*at_seq),
            HistoryAction::Rewind { target_seq, .. } => {
                let at_target = levels
                    .iter()
                    .rev()
                    .find(|(at, _)| *at <= *target_seq)
                    .map_or(-1, |(_, level)| *level);
                at_target.min(*at_seq)
            }
            HistoryAction::RunEnded { .. } => after,
        };
        levels.push((*at_seq, after));
    }
    after
}

/// 截至某序号（含）的折叠派生——rewind 边界校验用（回退后的模型视角先算
/// 一遍，检查工具配对是否完整再落账）
pub fn effective_messages_up_to(
    store: &dyn SessionStore,
    agent_id: &str,
    up_to_seq: i64,
) -> Result<Vec<AgentMessage>, RepoError> {
    let mut rows = load_messages(store, agent_id)?;
    rows.retain(|row| row.seq <= up_to_seq);
    let actions = load_actions(store, agent_id)?
        .into_iter()
        .filter(|action| action.at_seq <= up_to_seq)
        .collect::<Vec<_>>();
    Ok(fold_messages(&rows, &actions))
}

/// 折叠 AgentMessage 列表为「当前有效消息视图」。
fn fold_messages(rows: &[LoadedMessage], actions: &[HistoryActionEntry]) -> Vec<AgentMessage> {
    fold_entries(rows, actions)
        .into_iter()
        .map(|(_, message)| message)
        .collect()
}

/// 折叠成有效视图，条目带 seq。折叠规则只有一份（storage::history），写入路径
///（append.rs 的压缩边界换算）与它共用，所以对兄弟模块可见。
pub(crate) fn fold_entries(
    rows: &[LoadedMessage],
    actions: &[HistoryActionEntry],
) -> Vec<(i64, AgentMessage)> {
    let borrowed: Vec<(i64, &AgentMessage)> =
        rows.iter().map(|row| (row.seq, &row.message)).collect();
    crate::agent::storage::history::fold_entries(&borrowed, actions)
}

#[cfg(test)]
mod tests {
    use super::super::super::append::{append, write_history};
    use super::super::log::{load_actions, load_messages, load_messages_after};
    use super::super::timeline_rows;
    use super::{effective_messages, fold_messages, fold_start};
    use crate::agent::message::AgentMessage;
    use crate::agent::storage::history::HistoryWrite;
    use wem_agent_core::model::vocabulary::{ContentBlock, Tag};
    use wem_db::Db;

    /// 视图里的对话正文：空正文（回退动作的装饰行）不算对话内容
    fn view_texts(messages: &[AgentMessage]) -> Vec<&str> {
        messages
            .iter()
            .filter_map(|message| message.text_content())
            .filter(|text| !text.is_empty())
            .collect()
    }

    fn search_timeline(db: &Db, agent_id: &str, query: &str, limit: usize) -> Vec<AgentMessage> {
        timeline_rows(db, agent_id)
            .unwrap()
            .into_iter()
            .filter(|row| {
                row.message
                    .text_content()
                    .is_some_and(|text| text.contains(query))
            })
            .take(limit)
            .map(|row| row.message)
            .collect()
    }

    /// 标签随结果块进库、随有效视图读回：payload 就是消息的 JSON，块上的 tags
    /// 原样往返；没有标签的行读回是空
    #[test]
    fn tags_roundtrip_through_the_database_payload() {
        let db = crate::repo::init_memory_db();
        let tag = Tag::new(
            "file.seen",
            "l:/work/a.rs",
            serde_json::json!({ "version": "v1", "ranges": [[1, 3]], "exists": true }),
        );
        append(
            &db,
            "s1",
            Some("s1"),
            &AgentMessage::tool_results(vec![ContentBlock::ToolResult {
                tool_use_id: "t1".into(),
                content: vec![ContentBlock::Text { text: "ok".into() }],
                is_error: false,
                artifact: None,
                task_id: None,
                tags: vec![tag.clone()],
            }]),
            "t",
        )
        .unwrap();
        // 一行没有任何标签的记录：按 payload 形状直写进表
        let plain =
            r#"{"role":"user","kind":"conversation","content":[{"type":"text","text":"plain"}]}"#;
        db.with_connection(|conn| {
            conn.execute(
                "INSERT INTO agent_messages (agent_id, seq, type, payload, created_at, created_at_ms)
                 VALUES ('s1', 1, 'conversation', ?1, 't', 0)",
                [plain],
            )
            .unwrap();
        });

        let view = effective_messages(&db, "s1").unwrap();
        assert_eq!(view.len(), 2);
        let tags_of = |message: &AgentMessage| -> Vec<Tag> {
            message
                .content()
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::ToolResult { tags, .. } => Some(tags.clone()),
                    _ => None,
                })
                .flatten()
                .collect()
        };
        assert_eq!(tags_of(&view[0]), vec![tag], "标签随 payload 原样读回");
        assert!(tags_of(&view[1]).is_empty(), "没有标签的行读回是空");
    }

    #[test]
    fn tool_change_block_roundtrips_through_the_database_payload() {
        let db = crate::repo::init_memory_db();
        let added = wem_agent_core::model::ToolDef {
            name: "grep".into(),
            description: "搜索".into(),
            input_schema: serde_json::json!({ "type": "object" }),
        };
        let removed = wem_agent_core::model::ToolDef {
            name: "read_file".into(),
            description: "读文件".into(),
            input_schema: serde_json::json!({ "type": "object" }),
        };
        let message =
            AgentMessage::tool_change(vec![added.clone()], vec![removed.clone()], "工具变化");
        append(&db, "s1", Some("s1"), &message, "t").unwrap();
        let view = effective_messages(&db, "s1").unwrap();
        assert_eq!(view.len(), 1);
        assert_eq!(view[0].content(), message.content());
    }

    /// 清空边界：恢复会话时只重放清空之后的消息（/clear 的持久一半）。
    /// 只清内存不落边界，会让「界面空了、恢复后又全回来」
    #[test]
    fn cleared_boundary_resets_replay() {
        let db = crate::repo::init_memory_db();
        append(
            &db,
            "s1",
            Some("s1"),
            &AgentMessage::user("清空前的话"),
            "t",
        )
        .unwrap();
        write_history(&db, "s1", Some("s1"), &HistoryWrite::Clear, "t").unwrap();
        append(
            &db,
            "s1",
            Some("s1"),
            &AgentMessage::user("清空后的话"),
            "t",
        )
        .unwrap();

        let derived = effective_messages(&db, "s1").unwrap();
        assert_eq!(derived.len(), 1, "只该剩清空之后那条: {derived:?}");
        assert_eq!(
            derived[0].text_content(),
            Some("清空后的话"),
            "清空边界之前的消息不能重放回来"
        );

        let shown: Vec<AgentMessage> = timeline_rows(&db, "s1")
            .unwrap()
            .into_iter()
            .map(|row| row.message)
            .collect();
        assert_eq!(shown.len(), 1, "展示和搜索同样以清空后的对话为准");
        assert!(search_timeline(&db, "s1", "清空前", 10).is_empty());
    }

    /// 压缩边界晚于快照期间新增消息写入时，base_len 之后的条目重放必须保留。
    /// 只保存摘要和尾部会把边界之前的后加消息一起清掉，恢复后静默丢历史。
    #[test]
    fn compact_replay_keeps_messages_added_after_snapshot() {
        let db = crate::repo::init_memory_db();
        let snapshot: Vec<AgentMessage> = (0..6)
            .map(|i| AgentMessage::user(format!("m{i}")))
            .collect();
        for message in &snapshot {
            append(&db, "s1", Some("s1"), message, "t").unwrap();
        }
        append(&db, "s1", Some("s1"), &AgentMessage::user("after-1"), "t").unwrap();
        append(&db, "s1", Some("s1"), &AgentMessage::user("after-2"), "t").unwrap();
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Compact {
                summary: AgentMessage::compact("summary"),
                // 取代前 4 条（m0..m3），保留尾部 m4、m5
                replaced_messages: snapshot.len() - 2,
            },
            "t",
        )
        .unwrap();

        let derived = effective_messages(&db, "s1").unwrap();
        let texts: Vec<&str> = derived
            .iter()
            .filter_map(AgentMessage::text_content)
            .collect();
        assert_eq!(texts, ["summary", "m4", "m5", "after-1", "after-2"]);
    }

    /// 压缩边界按 seq 判定：回退过的行还留在消息记录上，数条数会把它们重新数回视图。
    #[test]
    fn compact_replay_uses_seq_boundary_not_row_count() {
        let db = crate::repo::init_memory_db();
        for i in 0..6 {
            append(
                &db,
                "s1",
                Some("s1"),
                &AgentMessage::user(format!("m{i}")),
                "t",
            )
            .unwrap();
        }
        // 回退到 m2：m3..m5 留在消息记录上，但已经不在视图里
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Rewind {
                target_seq: 2,
                snapshot_point: None,
                reason: "test".into(),
                notice: AgentMessage::user("rewound"),
            },
            "t",
        )
        .unwrap();

        let view_len = effective_messages(&db, "s1").unwrap().len();
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Compact {
                summary: AgentMessage::compact("summary"),
                // 只取代回退后视图的第一条，边界落在 seq 0
                replaced_messages: 1,
            },
            "t",
        )
        .unwrap();

        let derived = effective_messages(&db, "s1").unwrap();
        let texts: Vec<&str> = derived
            .iter()
            .filter_map(AgentMessage::text_content)
            .collect();
        assert_eq!(
            texts.len(),
            view_len,
            "压缩只该换成一条摘要，不应把回退掉的行数回来: {texts:?}"
        );
        assert_eq!(texts[0], "summary");
        assert!(
            !texts
                .iter()
                .any(|text| text == &"m3" || text == &"m4" || text == &"m5"),
            "回退掉的消息不能出现在压缩后的视图里: {texts:?}"
        );
    }

    /// 连续两次压缩：第二次的「被取代条数」从视图头数起（视图头是上一版
    /// 压缩消息，不是磁盘行 0）。按磁盘行号换算边界会把已压缩的内容在
    /// 重放时复活回来
    #[test]
    fn second_compaction_boundary_follows_the_view_head() {
        let db = crate::repo::init_memory_db();
        for i in 0..6 {
            append(
                &db,
                "s1",
                Some("s1"),
                &AgentMessage::user(format!("m{i}")),
                "t",
            )
            .unwrap();
        }
        // 第一次：取代前 4 条（m0..m3），视图变 [S1, m4, m5]
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Compact {
                summary: AgentMessage::compact("S1"),
                replaced_messages: 4,
            },
            "t",
        )
        .unwrap();
        // 第二次：取代视图前 2 条（S1 + m4），边界必须落在 m4 的 seq 上
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Compact {
                summary: AgentMessage::compact("S2"),
                replaced_messages: 2,
            },
            "t",
        )
        .unwrap();

        let texts: Vec<String> = effective_messages(&db, "s1")
            .unwrap()
            .iter()
            .filter_map(|message| message.text_content().map(str::to_string))
            .collect();
        assert_eq!(
            texts,
            ["S2".to_string(), "m5".to_string()],
            "第二次压缩后只剩新摘要与未参与压缩的尾部: {texts:?}"
        );
    }

    /// replaced_messages = 0 的语义是「只写摘要、不取代任何东西」：重放时
    /// 原始消息全保留
    #[test]
    fn compact_with_zero_replaced_only_prepends_summary() {
        let db = crate::repo::init_memory_db();
        for i in 0..3 {
            append(
                &db,
                "s1",
                Some("s1"),
                &AgentMessage::user(format!("m{i}")),
                "t",
            )
            .unwrap();
        }
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Compact {
                summary: AgentMessage::compact("summary"),
                replaced_messages: 0,
            },
            "t",
        )
        .unwrap();

        let texts: Vec<String> = effective_messages(&db, "s1")
            .unwrap()
            .iter()
            .filter_map(|message| message.text_content().map(str::to_string))
            .collect();
        assert_eq!(
            texts,
            [
                "summary".to_string(),
                "m0".to_string(),
                "m1".to_string(),
                "m2".to_string()
            ]
        );
    }

    // ─── 下界装载 ──────────────────────────────────────────────────

    /// 对照口径：读全部原始行再折叠（下界装载之前的做法）
    fn full_fold(db: &Db, agent_id: &str) -> Vec<AgentMessage> {
        fold_messages(
            &load_messages(db, agent_id).unwrap(),
            &load_actions(db, agent_id).unwrap(),
        )
    }

    fn user(db: &Db, agent_id: &str, text: &str) {
        append(db, agent_id, None, &AgentMessage::user(text), "t").unwrap();
    }

    fn compact(db: &Db, agent_id: &str, replaced_messages: usize) {
        write_history(
            db,
            agent_id,
            None,
            &HistoryWrite::Compact {
                summary: AgentMessage::compact("摘要"),
                replaced_messages,
            },
            "t",
        )
        .unwrap();
    }

    fn rewind(db: &Db, agent_id: &str, target_seq: i64) {
        write_history(
            db,
            agent_id,
            None,
            &HistoryWrite::Rewind {
                target_seq,
                snapshot_point: None,
                reason: "test".into(),
                notice: AgentMessage::notice("已回退"),
            },
            "t",
        )
        .unwrap();
    }

    fn start_of(db: &Db, agent_id: &str) -> i64 {
        fold_start(&load_actions(db, agent_id).unwrap())
    }

    /// 下界装载折叠出的视图必须与全量装载逐条相同；交回下界装载实际读了几行
    fn assert_same_view(db: &Db, agent_id: &str) -> usize {
        let bounded = effective_messages(db, agent_id).unwrap();
        let full = full_fold(db, agent_id);
        assert_eq!(
            format!("{bounded:?}"),
            format!("{full:?}"),
            "下界装载与全量装载折叠出的视图分叉"
        );
        load_messages_after(db, agent_id, start_of(db, agent_id))
            .unwrap()
            .len()
    }

    /// 验收：6 条历史压缩到第 4 条。视图 = 摘要接在最前 + 下界之后的 2 条，与
    /// 「全量装载再折叠」逐条相同；读进来的只有摘要与那 2 条，作废的 4 条不读
    #[test]
    fn bounded_load_matches_a_full_load_after_one_compaction() {
        let db = crate::repo::init_memory_db();
        for i in 0..6 {
            user(&db, "s1", &format!("m{i}"));
        }
        compact(&db, "s1", 4);

        assert_eq!(
            start_of(&db, "s1"),
            3,
            "下界 = 最后一次压缩的 replaced_through_seq"
        );
        assert_eq!(assert_same_view(&db, "s1"), 3, "只读摘要与下界之后的 2 条");
        assert_eq!(
            load_messages(&db, "s1").unwrap().len(),
            7,
            "对照：全量装载要读 7 行"
        );
        assert_eq!(
            view_texts(&effective_messages(&db, "s1").unwrap()),
            vec!["摘要", "m4", "m5"]
        );
    }

    /// 下界跟着历史操作走：没压缩过就是从头读（与从前的行为一字不差）；压缩多次
    /// 以最后一次为准；下界之后的新消息不动它；清空取清空点
    #[test]
    fn fold_start_follows_the_latest_compaction_and_the_clear() {
        let db = crate::repo::init_memory_db();
        for i in 0..6 {
            user(&db, "s1", &format!("m{i}"));
        }
        assert_eq!(start_of(&db, "s1"), -1, "没压缩过：从头读");
        assert_eq!(assert_same_view(&db, "s1"), 6);

        compact(&db, "s1", 4);
        assert_eq!(assert_same_view(&db, "s1"), 3);

        user(&db, "s1", "m6");
        user(&db, "s1", "m7");
        assert_eq!(
            assert_same_view(&db, "s1"),
            5,
            "下界不动，新消息接在后面一起读进来"
        );
        assert_eq!(
            view_texts(&effective_messages(&db, "s1").unwrap()),
            vec!["摘要", "m4", "m5", "m6", "m7"]
        );

        // 第二次压缩取代到 m4（视图前 2 条）：以它为准，从 m5 起读
        compact(&db, "s1", 2);
        assert_eq!(start_of(&db, "s1"), 4);
        assert_eq!(
            assert_same_view(&db, "s1"),
            5,
            "m5、m6、m7 与两份摘要：旧摘要读得进来，但已被第二次压缩折掉"
        );
        assert_eq!(
            view_texts(&effective_messages(&db, "s1").unwrap()),
            vec!["摘要", "m5", "m6", "m7"]
        );

        write_history(&db, "s1", None, &HistoryWrite::Clear, "t").unwrap();
        assert_eq!(assert_same_view(&db, "s1"), 0, "清空之后没有可见的行");
        assert!(effective_messages(&db, "s1").unwrap().is_empty());

        user(&db, "s1", "m8");
        assert_eq!(assert_same_view(&db, "s1"), 1);
        assert_eq!(
            view_texts(&effective_messages(&db, "s1").unwrap()),
            vec!["m8"]
        );
    }

    /// 压缩之后回退到边界之前：回退是「截到目标处，再接上回退点之后的消息」，
    /// 目标处当时的视图整个回来，下界必须跟着退回去。只看最后一次压缩的话，
    /// 装载的行里没有目标行，折叠找不到目标就把视图清空
    #[test]
    fn rewind_before_the_compaction_boundary_pulls_the_start_back() {
        let db = crate::repo::init_memory_db();
        for i in 0..6 {
            user(&db, "s1", &format!("m{i}"));
        }
        compact(&db, "s1", 4);
        assert_eq!(start_of(&db, "s1"), 3);

        rewind(&db, "s1", 0);
        assert_eq!(start_of(&db, "s1"), -1, "目标在一切操作之前：退回从头读");
        assert_same_view(&db, "s1");
        assert_eq!(
            view_texts(&effective_messages(&db, "s1").unwrap()),
            vec!["m0", "已回退"],
            "模型重新看到 m0：压缩对回退到的位置不再生效"
        );
    }

    /// 回退落在压缩摘要之后：目标处当时的视图以摘要打头，下界仍是压缩边界，
    /// 读的行不增
    #[test]
    fn rewind_after_the_compaction_summary_keeps_the_start() {
        let db = crate::repo::init_memory_db();
        for i in 0..6 {
            user(&db, "s1", &format!("m{i}"));
        }
        compact(&db, "s1", 4);
        user(&db, "s1", "m6");
        user(&db, "s1", "m7");

        rewind(&db, "s1", 7);
        assert_eq!(start_of(&db, "s1"), 3, "目标在摘要之后：下界仍是压缩边界");
        assert_eq!(assert_same_view(&db, "s1"), 6);
        assert_eq!(
            view_texts(&effective_messages(&db, "s1").unwrap()),
            vec!["摘要", "m4", "m5", "m6", "已回退"]
        );
    }

    /// 随机历史下的差分：消息、压缩、清空、回退、Run 收尾随机混排几百条历史，每写
    /// 一步就比较一次——下界装载折叠出的视图与全量装载逐条相同。单点用例钉不住
    /// 这些边界的全部组合，这条能
    #[test]
    fn bounded_load_folds_the_same_view_as_a_full_load_on_random_histories() {
        use crate::agent::runtime::{RunEnded, RunOutcome};

        /// 确定性的小伪随机数（xorshift64）：样本可复现，不为一条测试引入 rand
        struct Rng(u64);
        impl Rng {
            fn next(&mut self) -> u64 {
                self.0 ^= self.0 << 13;
                self.0 ^= self.0 >> 7;
                self.0 ^= self.0 << 17;
                self.0
            }

            fn below(&mut self, bound: u64) -> u64 {
                self.next() % bound
            }
        }

        let db = crate::repo::init_memory_db();
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        let (mut compactions, mut clears, mut rewinds) = (0, 0, 0);
        for history in 0..300 {
            let agent_id = format!("rand-{history}");
            for _ in 0..(6 + rng.below(30)) {
                let last_seq = super::super::max_seq(&db, &agent_id).unwrap().unwrap_or(-1);
                match rng.below(100) {
                    // 消息：用户与助手交替；少数是摘要行（折叠时跳过不进视图，
                    // 但它的 seq 可以是历史操作的锚点）
                    roll if roll < 4 => {
                        append(
                            &db,
                            &agent_id,
                            None,
                            &AgentMessage::compact(format!("S{}", last_seq + 1)),
                            "t",
                        )
                        .unwrap();
                    }
                    roll if roll < 62 => {
                        let text = format!("m{}", last_seq + 1);
                        let message = if last_seq % 2 == 0 {
                            AgentMessage::user(text)
                        } else {
                            AgentMessage::assistant(text)
                        };
                        append(&db, &agent_id, None, &message, "t").unwrap();
                    }
                    // 压缩：取代当前有效视图里随机的条数（0 = 只写摘要）。条数按全量
                    // 折叠数，不借助被测的下界装载
                    roll if roll < 80 => {
                        compactions += 1;
                        let view_len = full_fold(&db, &agent_id).len();
                        write_history(
                            &db,
                            &agent_id,
                            None,
                            &HistoryWrite::Compact {
                                summary: AgentMessage::compact(format!("摘要 {history}")),
                                replaced_messages: rng.below(view_len as u64 + 1) as usize,
                            },
                            "t",
                        )
                        .unwrap();
                    }
                    roll if roll < 88 => {
                        clears += 1;
                        write_history(&db, &agent_id, None, &HistoryWrite::Clear, "t").unwrap();
                    }
                    roll if roll < 97 => {
                        rewinds += 1;
                        // 目标多数落在已有消息上，偶尔越界：演一个找不到目标的回退
                        let target_seq = if last_seq >= 0 && rng.below(8) == 0 {
                            last_seq + 1 + rng.below(3) as i64
                        } else {
                            rng.below((last_seq + 2) as u64) as i64 - 1
                        };
                        rewind(&db, &agent_id, target_seq);
                    }
                    _ => {
                        write_history(
                            &db,
                            &agent_id,
                            None,
                            &HistoryWrite::RunEnded {
                                run: RunEnded {
                                    outcome: RunOutcome::Completed,
                                    error: None,
                                    at: "t".into(),
                                },
                            },
                            "t",
                        )
                        .unwrap();
                    }
                }
                let bounded = effective_messages(&db, &agent_id).unwrap();
                let full = full_fold(&db, &agent_id);
                assert_eq!(
                    format!("{bounded:?}"),
                    format!("{full:?}"),
                    "历史 {agent_id}：这一步之后两种装载分叉"
                );
            }
        }
        assert!(
            compactions >= 300 && clears >= 100 && rewinds >= 200,
            "样本要真的覆盖到每种操作：压缩 {compactions} 清空 {clears} 回退 {rewinds}"
        );
    }
}
