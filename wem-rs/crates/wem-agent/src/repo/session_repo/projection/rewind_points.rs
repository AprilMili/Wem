//! 回退点：可选的对话回退目标、配对完整性与可见性判定

use wem_db::{RepoError, SessionStore};

use wem_agent_core::model::vocabulary::ContentBlock;

use crate::agent::message::{AgentMessage, MessageKind};
use crate::agent::storage::history::HistoryAction;

use super::log::{load_actions, load_messages};
use super::timeline_view::display_rows;

/// 回退目标是否仍在当前展示视图里。已被 earlier Rewound 遮蔽的事件不能再作为
/// 新目标，否则会把已经放弃的路径复活。
///
/// 读失败返回 Err：界面要能报「读不到历史」，而不是显示「回退点不可用」。
pub fn rewind_target_visible(
    store: &dyn SessionStore,
    agent_id: &str,
    target_seq: i64,
) -> Result<bool, RepoError> {
    let rows = load_messages(store, agent_id)?;
    let actions = load_actions(store, agent_id)?;
    Ok(display_rows(&rows, &actions)
        .iter()
        .any(|row| row.seq == target_seq))
}

/// 判断 restore intent 对应的回退边界是否已经提交。恢复意向记录了操作前
/// 的最大 seq，用它排除历史上同 target_seq 的旧回退。
pub fn rewind_committed_after(
    store: &dyn SessionStore,
    agent_id: &str,
    target_seq: i64,
    before_seq: i64,
) -> Result<bool, RepoError> {
    for payload in store.history_action_payloads_since(agent_id, before_seq)? {
        let Ok(action) = serde_json::from_str::<HistoryAction>(&payload) else {
            continue;
        };
        if matches!(
            action,
            HistoryAction::Rewind {
                target_seq: event_seq,
                ..
            } if event_seq == target_seq
        ) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 回退点对应的消息边界
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RewindPointKind {
    UserMessage,
    AssistantMessage,
}

/// 一个可用的对话回退点。
///
/// id 由内核生成，客户端只展示 label 并把 id 原样带回。当前版本的 id 可以映射
/// 到线性事件序号；未来若引入树节点，id 的编码可以更换，客户端交互不需要跟着改。
#[derive(Debug, Clone)]
pub struct RewindPoint {
    pub id: String,
    pub kind: RewindPointKind,
    pub created_at: String,
    pub label: String,
    pub snapshot_point: Option<String>,
    pub files: Vec<String>,
}

/// 内核内部使用的回退候选：只把用户可理解的边界交给客户端，加上当前线性
/// 存储的边界序号。排队输入、任务边界与压缩事件仍留在内核轨迹里
#[derive(Clone)]
pub struct RewindCandidate {
    pub point: RewindPoint,
    pub target_seq: i64,
}

/// /rewind 是选择器，不是历史导出。只保留最近一段可选项，避免大会话把
/// 数万条边界和无界响应一起塞给客户端。
const REWIND_POINT_LIMIT: usize = 200;

#[derive(Default)]
struct ToolPairCursor {
    uses: std::collections::HashSet<String>,
    results: std::collections::HashSet<String>,
}

impl ToolPairCursor {
    fn observe(&mut self, message: &AgentMessage) {
        for block in message.content() {
            match block {
                ContentBlock::ToolUse { id, .. } => {
                    if !self.results.remove(id) {
                        self.uses.insert(id.clone());
                    }
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    // 与已出现的 tool_use 配上对就消掉它；否则先记下这个孤立结果
                    let paired = self.uses.remove(tool_use_id);
                    if !paired {
                        self.results.insert(tool_use_id.clone());
                    }
                }
                _ => {}
            }
        }
    }

    fn complete(&self) -> bool {
        self.uses.is_empty() && self.results.is_empty()
    }
}

/// 读失败返回 Err：选择器为空与读不出来不是一回事（见本模块头注释）。
pub fn rewind_candidates(
    store: &dyn SessionStore,
    agent_id: &str,
) -> Result<Vec<RewindCandidate>, RepoError> {
    let rows = load_messages(store, agent_id)?;
    let actions = load_actions(store, agent_id)?;
    let mut pairs = ToolPairCursor::default();
    let mut out = std::collections::VecDeque::with_capacity(REWIND_POINT_LIMIT);
    for row in display_rows(&rows, &actions) {
        pairs.observe(&row.message);
        let message = &row.message;
        if !matches!(message.kind(), MessageKind::User | MessageKind::Assistant) {
            continue;
        }
        if !pairs.complete() {
            continue;
        }
        let prefix = if message.kind() == &MessageKind::User {
            "用户"
        } else {
            "助手"
        };
        let preview = message.text_content().unwrap_or("（无文本预览）").trim();
        let target_seq = row.seq;
        let point = RewindPoint {
            id: format!("seq-{target_seq}"),
            kind: if message.kind() == &MessageKind::User {
                RewindPointKind::UserMessage
            } else {
                RewindPointKind::AssistantMessage
            },
            created_at: row.created_at.clone(),
            label: format!("{prefix}：{}", crate::text::truncate_chars(preview, 80)),
            snapshot_point: None,
            files: Vec::new(),
        };
        out.push_back(RewindCandidate { point, target_seq });
        if out.len() > REWIND_POINT_LIMIT {
            out.pop_front();
        }
    }
    Ok(out.into_iter().collect())
}

/// 工具调用与结果的配对完整性：截断后的消息里每个 ToolUse 都有对应的
/// ToolResult，反之亦然。rewind 边界校验用——拆散配对会导致
/// Anthropic/DeepSeek 端点 400
pub(crate) fn tool_pairs_complete(messages: &[AgentMessage]) -> bool {
    use std::collections::HashSet;
    let mut uses: HashSet<&str> = HashSet::new();
    let mut results: HashSet<&str> = HashSet::new();
    for m in messages {
        for b in m.content() {
            match b {
                ContentBlock::ToolUse { id, .. } => {
                    uses.insert(id.as_str());
                }
                ContentBlock::ToolResult { tool_use_id, .. } => {
                    results.insert(tool_use_id.as_str());
                }
                _ => {}
            }
        }
    }
    uses == results
}

#[cfg(test)]
mod tests {
    use super::super::super::append::{append, write_history};
    use super::super::effective_view::{effective_messages, effective_messages_up_to};
    use super::super::log::load_messages;
    use super::super::timeline_rows;
    use super::{
        REWIND_POINT_LIMIT, rewind_candidates, rewind_target_visible, tool_pairs_complete,
    };
    use crate::agent::message::{AgentMessage, MessageSender};
    use crate::agent::storage::history::HistoryWrite;
    use wem_agent_core::model::vocabulary::ContentBlock;
    use wem_db::Db;

    /// 回退动作写下的装饰行：正文为空，不参与「视图里还剩哪些对话」的断言
    fn empty_notice() -> AgentMessage {
        AgentMessage::notice(MessageSender::new(MessageSender::SYSTEM), "")
    }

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

    /// 对话回退：物理行全保留、有效视图截断到目标边界、回退后还能继续追加。
    /// 这是 rewind 的核心不变量——不删旧事件，只改变派生视图
    #[test]
    fn rewind_truncates_effective_history_and_keeps_physical_rows() {
        let db = crate::repo::init_memory_db();
        let seq_a = append(&db, "s1", Some("s1"), &AgentMessage::user("A"), "t").unwrap();
        let seq_b = append(&db, "s1", Some("s1"), &AgentMessage::user("B"), "t").unwrap();
        let seq_c = append(&db, "s1", Some("s1"), &AgentMessage::user("C"), "t").unwrap();
        // 回退到 B（含），把 C 回退掉
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Rewind {
                target_seq: seq_b,
                snapshot_point: None,
                reason: "undo".into(),
                notice: empty_notice(),
            },
            "t",
        )
        .unwrap();
        // 回退后继续追加：D 应该接在 B 之后
        let seq_d = append(&db, "s1", Some("s1"), &AgentMessage::user("D"), "t").unwrap();

        // 有效视图 = A, B, D（C 被回退掉，D 续上）
        let derived = effective_messages(&db, "s1").unwrap();
        let texts = view_texts(&derived);
        assert_eq!(
            texts,
            vec!["A", "B", "D"],
            "回退后有效视图不对: {derived:?}"
        );

        // 物理行全保留：5 条都在（A/B/C/Rewound/D）
        let events = load_messages(&db, "s1").unwrap();
        assert_eq!(events.len(), 5, "旧事件不得物理删除");
        assert!(events.iter().any(|e| e.seq == seq_a));
        assert!(events.iter().any(|e| e.seq == seq_b));
        assert!(events.iter().any(|e| e.seq == seq_c), "被回退的 C 仍在盘上");

        // 展示视图也截断（不展示被回退掉的 C）
        let shown: Vec<AgentMessage> = timeline_rows(&db, "s1")
            .unwrap()
            .into_iter()
            .map(|row| row.message)
            .collect();
        let shown_texts = view_texts(&shown);
        assert_eq!(
            shown_texts,
            vec!["A", "B", "D"],
            "展示视图也要截断: {shown:?}"
        );

        // 搜索与回退目标都基于当前有效视图：C 物理存在，但不能被找回或复活
        assert!(search_timeline(&db, "s1", "C", 10).is_empty());
        assert_eq!(search_timeline(&db, "s1", "D", 10).len(), 1);
        assert!(!rewind_target_visible(&db, "s1", seq_c).unwrap());
        assert!(rewind_target_visible(&db, "s1", seq_b).unwrap());

        let points = rewind_candidates(&db, "s1").unwrap();
        let targets: Vec<i64> = points.iter().map(|point| point.target_seq).collect();
        assert_eq!(
            targets,
            vec![seq_a, seq_b, seq_d],
            "回退点只来自当前有效视图，最后一条完整消息也可选"
        );
        assert!(
            points
                .iter()
                .all(|point| point.point.id == format!("seq-{}", point.target_seq))
        );
    }

    /// 回退边界不能拆散 tool_use ↔ tool_result 配对；完整的才放行
    #[test]
    fn rewind_boundary_respects_tool_pairs() {
        let db = crate::repo::init_memory_db();

        // 一轮完整工具交互：assistant tool_use + tool_result
        let use_msg = AgentMessage::assistant_blocks(
            MessageSender::new(MessageSender::ASSISTANT),
            vec![ContentBlock::ToolUse {
                id: "call_1".into(),
                name: "read_file".into(),
                input: serde_json::json!({}),
            }],
        );
        let result_msg = AgentMessage::tool_results(
            MessageSender::new(MessageSender::TOOL),
            vec![ContentBlock::ToolResult {
                tool_use_id: "call_1".into(),
                content: vec![ContentBlock::Text { text: "ok".into() }],
                is_error: false,
                artifact: None,
                task_id: None,
            }],
        );
        let seq_user = append(&db, "s1", Some("s1"), &AgentMessage::user("hi"), "t").unwrap();
        let seq_use = append(&db, "s1", Some("s1"), &use_msg, "t").unwrap();
        let seq_result = append(&db, "s1", Some("s1"), &result_msg, "t").unwrap();

        // 截到 tool_use 之后、tool_result 之前 → 孤儿 tool_use，不完整
        let mid = effective_messages_up_to(&db, "s1", seq_use).unwrap();
        assert!(!tool_pairs_complete(&mid), "截在配对中间应判不完整");
        // 截到 tool_result 之后 → 完整
        let whole = effective_messages_up_to(&db, "s1", seq_result).unwrap();
        assert!(tool_pairs_complete(&whole), "整轮工具交互应判完整");

        let points = rewind_candidates(&db, "s1").unwrap();
        assert_eq!(
            points
                .iter()
                .map(|point| point.target_seq)
                .collect::<Vec<_>>(),
            vec![seq_user],
            "工具调用后、结果返回前不能提供回退点"
        );
        assert!(seq_result > seq_use);
    }

    #[test]
    fn rewind_candidates_keep_only_the_recent_window() {
        let db = crate::repo::init_memory_db();
        let mut seqs = Vec::new();
        for index in 0..REWIND_POINT_LIMIT + 25 {
            seqs.push(
                append(
                    &db,
                    "s1",
                    Some("s1"),
                    &AgentMessage::user(format!("message-{index}")),
                    "t",
                )
                .unwrap(),
            );
        }

        let points = rewind_candidates(&db, "s1").unwrap();

        assert_eq!(points.len(), REWIND_POINT_LIMIT);
        assert_eq!(points.first().unwrap().target_seq, seqs[25]);
        assert_eq!(points.last().unwrap().target_seq, *seqs.last().unwrap());
    }

    /// 多条 rewind 事件按 seq 顺序依次折叠，后一条以「当时」的投影为基准
    #[test]
    fn rewind_stacks_in_order() {
        let db = crate::repo::init_memory_db();
        let seq_a = append(&db, "s1", Some("s1"), &AgentMessage::user("A"), "t").unwrap();
        let seq_b = append(&db, "s1", Some("s1"), &AgentMessage::user("B"), "t").unwrap();
        let seq_c = append(&db, "s1", Some("s1"), &AgentMessage::user("C"), "t").unwrap();
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Rewind {
                target_seq: seq_b,
                snapshot_point: None,
                reason: "undo".into(),
                notice: empty_notice(),
            },
            "t",
        )
        .unwrap();
        append(&db, "s1", Some("s1"), &AgentMessage::user("D"), "t").unwrap();
        // 再回退到 A：A/B/C/D 全被截掉，只剩 A
        write_history(
            &db,
            "s1",
            Some("s1"),
            &HistoryWrite::Rewind {
                target_seq: seq_a,
                snapshot_point: None,
                reason: "further".into(),
                notice: empty_notice(),
            },
            "t",
        )
        .unwrap();

        let derived = effective_messages(&db, "s1").unwrap();
        let texts = view_texts(&derived);
        assert_eq!(texts, vec!["A"], "多条回退按序折叠: {derived:?}");
        assert!(seq_c > seq_b, "测试前提：seq 单调递增");
    }
}
