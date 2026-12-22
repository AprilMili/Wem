//! 用户历史分页：消息 + 压缩/清空/回退/RunEnded 边界，按消息条数分页

use std::collections::HashSet;

use wem_db::{RepoError, SessionStore};

use crate::agent::message::{AgentMessage, MessageKind};
use crate::agent::runtime::RunEnded;
use crate::agent::storage::history::{HistoryAction, HistoryActionEntry};

use super::log::{load_actions, load_messages};

/// 界面历史里的一条事实：一条消息，或一处边界。压缩处只标一个边界——完整摘要
/// 属于事件流，历史列表要说明「这里发生过压缩」，不把摘要复制一遍。
#[derive(Debug, Clone)]
pub enum HistoryEntry {
    Message {
        seq: i64,
        message: AgentMessage,
    },
    CompactBoundary {
        seq: i64,
    },
    Cleared {
        seq: i64,
    },
    Rewound {
        seq: i64,
        target_seq: i64,
        reason: String,
    },
    RunEnded {
        seq: i64,
        run: RunEnded,
    },
}

/// 单页历史。cursor 是内核生成的不透明偏移，客户端只原样带回。
#[derive(Debug, Clone, Default)]
pub struct HistoryPage {
    pub entries: Vec<HistoryEntry>,
    pub next_cursor: Option<String>,
}

/// UI 历史分页：保留原始消息和压缩/清空/回退/RunEnded 边界。
/// cursor 为空时取最新一页；返回的 next_cursor 用于继续向前翻旧记录。
/// 读失败返回 Err——空页与读失败在结果上不是一回事。
pub fn history_page(
    store: &dyn SessionStore,
    agent_id: &str,
    cursor: Option<&str>,
    limit: usize,
) -> Result<HistoryPage, RepoError> {
    let rows = load_messages(store, agent_id)?;
    let actions = load_actions(store, agent_id)?;
    let summary_seqs = rows
        .iter()
        .filter(|row| row.message.kind() == &MessageKind::Compact)
        .map(|row| row.seq)
        .collect::<HashSet<_>>();
    let mut entries = Vec::new();
    let first_seq = rows.first().map_or(i64::MAX, |row| row.seq);
    let mut action_idx = 0;
    while action_idx < actions.len() && actions[action_idx].at_seq < first_seq {
        apply_action_to_entries(&mut entries, &actions[action_idx], &summary_seqs);
        action_idx += 1;
    }
    for row in rows {
        if row.message.kind() != &MessageKind::Environment
            && row.message.kind() != &MessageKind::Compact
        {
            entries.push(HistoryEntry::Message {
                seq: row.seq,
                message: row.message,
            });
        }
        while action_idx < actions.len() && actions[action_idx].at_seq == row.seq {
            apply_action_to_entries(&mut entries, &actions[action_idx], &summary_seqs);
            action_idx += 1;
        }
    }
    while action_idx < actions.len() {
        apply_action_to_entries(&mut entries, &actions[action_idx], &summary_seqs);
        action_idx += 1;
    }

    let limit = limit.max(1);
    let end = cursor
        .and_then(|value| value.parse::<usize>().ok())
        .unwrap_or(entries.len())
        .min(entries.len());
    // 分页预算按「消息条数」算，不按条目：run_ended / 压缩边界这类标记只是
    // 夹在消息之间的装饰。按条目数分页时，标记密集的尾部会把整页占满——
    // 客户端拿到「最新一页」里一条消息都没有，界面当成空会话（实拍：进入
    // 会话显示欢迎卡，往回滚才出历史）
    let mut start = end;
    let mut messages = 0usize;
    while start > 0 && messages < limit {
        start -= 1;
        if is_message_entry(&entries[start]) {
            messages += 1;
        }
    }
    // 分页边界不能切开「工具调用 + 其结果」：翻页交界处若把结果单独带过来，
    // 前插后就是一张没有调用的孤立结果卡。向前让位到调用处（宁可多带几条）
    while start > 0 && is_tool_result_entry(&entries[start]) {
        start -= 1;
    }
    let page = entries[start..end].to_vec();
    Ok(HistoryPage {
        entries: page,
        next_cursor: (start > 0).then(|| start.to_string()),
    })
}

/// 该条目是否是工具结果（分页边界让位用：结果必须跟它的调用同页）
fn is_message_entry(entry: &HistoryEntry) -> bool {
    matches!(entry, HistoryEntry::Message { .. })
}

fn is_tool_result_entry(entry: &HistoryEntry) -> bool {
    let HistoryEntry::Message { message, .. } = entry else {
        return false;
    };
    message.kind() == &MessageKind::ToolResult
}

fn apply_action_to_entries(
    entries: &mut Vec<HistoryEntry>,
    row: &HistoryActionEntry,
    summary_seqs: &HashSet<i64>,
) {
    match &row.action {
        HistoryAction::Compact { summary_seq, .. } => {
            if summary_seqs.contains(summary_seq) {
                // 压缩只影响模型视图：界面历史保留全部原始消息，只在这里打一个标记
                // （用户要能回看压缩之前的完整对话）
                entries.push(HistoryEntry::CompactBoundary { seq: row.seq });
            }
        }
        HistoryAction::Clear => {
            entries.clear();
            entries.push(HistoryEntry::Cleared { seq: row.seq });
        }
        HistoryAction::Rewind {
            target_seq, reason, ..
        } => {
            let keep = entries
                .iter()
                .position(|entry| history_entry_seq(entry) == *target_seq)
                .map(|index| index + 1)
                .unwrap_or(0);
            entries.truncate(keep);
            entries.push(HistoryEntry::Rewound {
                seq: row.seq,
                target_seq: *target_seq,
                reason: reason.clone(),
            });
        }
        HistoryAction::RunEnded { run } => {
            entries.push(HistoryEntry::RunEnded {
                seq: row.seq,
                run: run.clone(),
            });
        }
    }
}

fn history_entry_seq(entry: &HistoryEntry) -> i64 {
    match entry {
        HistoryEntry::Message { seq, .. }
        | HistoryEntry::CompactBoundary { seq, .. }
        | HistoryEntry::Cleared { seq }
        | HistoryEntry::Rewound { seq, .. }
        | HistoryEntry::RunEnded { seq, .. } => *seq,
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::append::{append, write_history};
    use super::{HistoryEntry, history_page};
    use crate::agent::message::{AgentMessage, MessageSender};
    use crate::agent::storage::history::HistoryWrite;

    /// 压缩只影响模型视图：界面历史保留压缩之前的全部消息，只留一个边界标记。
    #[test]
    fn history_page_keeps_messages_before_compact_boundary() {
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
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Compact {
                summary: AgentMessage::compact(MessageSender::new(MessageSender::USER), "summary"),
                replaced_messages: 4,
            },
            "t",
        )
        .unwrap();

        let page = history_page(&db, "s1", None, 100).unwrap();
        let texts: Vec<&str> = page
            .entries
            .iter()
            .filter_map(|entry| match entry {
                HistoryEntry::Message { message, .. } => message.text_content(),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            ["m0", "m1", "m2", "m3", "m4", "m5"],
            "压缩不能从界面历史里删消息: {texts:?}"
        );
        assert!(
            page.entries
                .iter()
                .any(|entry| matches!(entry, HistoryEntry::CompactBoundary { .. })),
            "压缩处要留一个边界标记"
        );
    }

    /// 压缩摘要的正文不进界面历史：历史页里只有一个边界标记，摘要属于事件流
    #[test]
    fn compact_boundary_carries_no_summary_text() {
        let db = crate::repo::init_memory_db();
        append(
            &db,
            "s1",
            Some("s1"),
            &AgentMessage::user("before compact"),
            "t",
        )
        .unwrap();
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Compact {
                summary: AgentMessage::compact(
                    MessageSender::new(MessageSender::USER),
                    "x".repeat(100_000),
                ),
                replaced_messages: 1,
            },
            "t",
        )
        .unwrap();

        let page = history_page(&db, "s1", None, 100).unwrap();
        assert!(
            page.entries
                .iter()
                .any(|entry| matches!(entry, HistoryEntry::CompactBoundary { .. })),
            "压缩处要留一个边界标记"
        );
        assert!(
            format!("{page:?}").len() < 4_096,
            "压缩摘要的正文不能进历史页"
        );
    }

    /// 分页预算按「消息条数」算：尾部堆满 run_ended 标记时，最新一页仍要
    /// 带满消息——按条目数分页会让「最新一页」一条消息都没有，界面当成
    /// 空会话（实拍：进入会话显示欢迎卡，往回滚才出历史）
    #[test]
    fn history_page_counts_messages_not_markers() {
        let db = crate::repo::init_memory_db();
        for i in 0..5 {
            append(
                &db,
                "s1",
                Some("s1"),
                &AgentMessage::user(format!("m{i}")),
                "t",
            )
            .unwrap();
        }
        // 尾部堆 30 条运行结束标记（实拍会话里就有 99 条连续标记）
        for _ in 0..30 {
            write_history(
                &db,
                "s1",
                Some("s1"),
                &HistoryWrite::RunEnded {
                    run: crate::agent::runtime::RunEnded {
                        outcome: crate::agent::runtime::RunOutcome::Completed,
                        error: None,
                        at: "t".into(),
                    },
                },
                "t",
            )
            .unwrap();
        }

        let page = history_page(&db, "s1", None, 3).unwrap();
        let texts: Vec<String> = page
            .entries
            .iter()
            .filter_map(|entry| match entry {
                HistoryEntry::Message { message, .. } => message.text_content().map(str::to_string),
                _ => None,
            })
            .collect();
        assert_eq!(
            texts,
            ["m2".to_string(), "m3".to_string(), "m4".to_string()],
            "最新一页要带满 3 条消息（标记不占预算）: {texts:?}"
        );
    }

    /// 读失败必须交回调用方：返回一页空白会让界面把「读不出来」显示成
    /// 「这个会话没有历史」，用户无从知道自己的记录还在不在
    #[test]
    fn history_page_reports_read_failures_instead_of_an_empty_page() {
        let db = crate::repo::init_memory_db();
        append(&db, "s1", Some("s1"), &AgentMessage::user("hi"), "t").unwrap();
        db.with_connection(|conn| conn.execute("DROP TABLE agent_messages", []).unwrap());

        let error = history_page(&db, "s1", None, 100)
            .expect_err("消息日志读不出来时必须报错，不能返回空页");
        assert!(
            error.to_string().contains("agent_messages"),
            "错误要指向读失败的那张表: {error}"
        );
    }
}
