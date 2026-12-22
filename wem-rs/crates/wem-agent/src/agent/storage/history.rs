//! 消息记录的写命令与读侧折叠（历史动作）：存储这一侧的词汇。
//!
//! 一条消息的原子形状在 agent::message（内核形状转出），Run 的终态事实在
//! agent::runtime::run_ended。「往记录里写什么」（HistoryWrite、InputCommand、
//! PersistFn、InputPersistFn）与「读侧怎么把辅助索引折回消息列表」
//!（HistoryAction 与本文件的 fold_entries）是业务的事，定义在这里——内核只有
//! 记录出口（runtime::recorder：交事实，不碰存储）。
//!
//! 折叠规则只有一份：数据库（repo::session_repo）与 JSONL（storage::jsonl）两条
//! 存储各自决定行怎么存，重放出「消息行 + 历史操作」之后都交给 fold_entries。

use wem_agent_core::agent::message::{AgentMessage, MessageKind};
use wem_agent_core::agent::runtime::RecorderBoundary;
use wem_agent_core::agent::runtime::RunEnded;

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

use wem_agent_core::agent::inbox::DeliveryTiming;

/// 写入历史时使用的命令；AgentMessage 与其余变体落在不同的存储。
/// serde 形状是 JSONL 文件的格式（storage::jsonl 一行一条）：改任何标签或字段，
/// 旧文件就读丢
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HistoryWrite {
    Message(AgentMessage),
    Compact {
        /// 必须是 Compact 消息（AgentMessage::compact 构造）：重放靠种类认出
        /// 压缩边界，写入侧不改它的种类
        summary: AgentMessage,
        /// 被取代的前导消息条数（从当前消息列表头部算起）；0 = 只写了压缩消息。
        /// 消息记录据此换算成边界 seq，尾部内容不复制
        replaced_messages: usize,
    },
    Clear,
    Rewind {
        /// 保留到哪条消息（含）：之后的消息不再进模型视图，但行一条不删
        target_seq: i64,
        snapshot_point: Option<String>,
        reason: String,
        /// 回退之后进视图的通知：告诉模型用户放弃了后续走向。它跟在回退操作
        /// 之后进记录，所以落在新的有效视图里
        notice: AgentMessage,
    },
    RunEnded {
        run: RunEnded,
    },
}

/// 待处理输入的非历史写入指令。历史侧的写入都走 HistoryWrite；只有尚未进入
/// 对话的输入需要单独的入队与销账。崩溃恢复不做「重新入队」：没消费的输入
/// 由 claim_pending_queued_inputs 原样转成正式消息并销账（转正与删账同一事务）
#[derive(Debug, Clone)]
pub enum InputCommand {
    Enqueue {
        id: String,
        delivery: DeliveryTiming,
        message: AgentMessage,
    },
    Claim {
        ids: Vec<String>,
    },
}

/// 历史写入回调（装配时注入）。落盘键（主 = 会话 id、子 = agent_id）在构造
/// 闭包时固化，不随调用传递——调用方不知道自己写哪条流，也不该知道。
pub type PersistFn = Arc<dyn Fn(HistoryWrite) -> Result<(), String> + Send + Sync>;

pub type InputPersistFn = Arc<dyn Fn(InputCommand) -> Result<(), String> + Send + Sync>;

// ─── 内核边界 → 写命令 ────────────────────────────────────────

/// 上下文管理器交来的边界翻成数据库写命令。回退经记录出口时没有文件快照点，
/// 通知就是原因本身；带快照点的回退仍由会话直接写 HistoryWrite::Rewind
impl From<RecorderBoundary> for HistoryWrite {
    fn from(boundary: RecorderBoundary) -> Self {
        match boundary {
            RecorderBoundary::Compact {
                summary,
                replaced_messages,
            } => HistoryWrite::Compact {
                summary,
                replaced_messages,
            },
            RecorderBoundary::Clear => HistoryWrite::Clear,
            RecorderBoundary::Rewind { target_seq, reason } => HistoryWrite::Rewind {
                target_seq: target_seq as i64,
                snapshot_point: None,
                notice: AgentMessage::user(reason.clone()),
                reason,
            },
        }
    }
}

/// 消息记录上消息之外的第二类事实（读侧折叠的词汇）。
/// serde 形状是持久形状的一部分：改任何字段或标签，老行就读丢。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HistoryAction {
    Compact {
        summary_seq: i64,
        /// 压缩取代到哪一条为止（seq）：上下文 = 压缩消息 + seq 更大的原始消息
        replaced_through_seq: i64,
    },
    Clear,
    Rewind {
        target_seq: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot_point: Option<String>,
        reason: String,
    },
    RunEnded {
        run: RunEnded,
    },
}

impl HistoryAction {
    pub fn type_name(&self) -> &'static str {
        match self {
            Self::Compact { .. } => "compact",
            Self::Clear => "clear",
            Self::Rewind { .. } => "rewind",
            Self::RunEnded { .. } => "run_ended",
        }
    }
}

/// 一条读出来的历史操作及其落点：在哪个消息序号处生效，自己在操作流里排第几。
/// 落点规则（压缩挂在自己的摘要上，清空、回退、运行结束挂在当时最后一条消息上）
/// 由写入侧定：数据库在 append.rs 写行时算，JSONL 在读回时按同一规则放回。
/// 经 repo::session_repo::load_actions 出线，所以是 pub
#[derive(Debug, Clone)]
pub struct HistoryActionEntry {
    pub seq: i64,
    pub at_seq: i64,
    pub action: HistoryAction,
}

// ─── 读侧折叠：有效视图 ─────────────────────────────────────────

/// 把消息记录与历史操作折成「当前有效的模型视图」，条目带 seq。
///
/// 消息按 seq 升序，操作在自己的 at_seq 处生效。压缩让旧摘要消隐、清空清掉全部、
/// 回退把视图截到目标处（目标处当时的视图整个回来，再接上回退点之后的消息）；
/// 行一条都不删——回退之后还要能往回看。环境注入不作为普通行进视图（它只进
/// 当次请求），压缩消息只经压缩操作进视图头。
///
/// 按 seq 判边界、不按条数数：回退过的会话里，行还在消息记录上但已经不在视图里。
/// 数据库与 JSONL 两条重放路、写入侧的压缩边界换算（replaced_through_seq）
/// 都走这一个定义
pub(crate) fn fold_entries(
    rows: &[(i64, &AgentMessage)],
    actions: &[HistoryActionEntry],
) -> Vec<(i64, AgentMessage)> {
    let summaries = rows
        .iter()
        .filter(|(_, message)| message.kind() == &MessageKind::Compact)
        .map(|(seq, message)| (*seq, (**message).clone()))
        .collect::<HashMap<_, _>>();
    let mut out: Vec<(i64, AgentMessage)> = Vec::new();
    let mut action_idx = 0;
    let first_seq = rows.first().map_or(i64::MAX, |(seq, _)| *seq);
    while action_idx < actions.len() && actions[action_idx].at_seq < first_seq {
        apply_action_to_view(&mut out, rows, actions, action_idx, &summaries);
        action_idx += 1;
    }
    for (seq, message) in rows {
        if message.kind() != &MessageKind::Environment && message.kind() != &MessageKind::Compact {
            out.push((*seq, (**message).clone()));
        }
        while action_idx < actions.len() && actions[action_idx].at_seq == *seq {
            apply_action_to_view(&mut out, rows, actions, action_idx, &summaries);
            action_idx += 1;
        }
    }
    while action_idx < actions.len() {
        apply_action_to_view(&mut out, rows, actions, action_idx, &summaries);
        action_idx += 1;
    }
    out
}

fn apply_action_to_view(
    out: &mut Vec<(i64, AgentMessage)>,
    rows: &[(i64, &AgentMessage)],
    actions: &[HistoryActionEntry],
    action_idx: usize,
    summaries: &HashMap<i64, AgentMessage>,
) {
    match &actions[action_idx].action {
        HistoryAction::Compact {
            summary_seq,
            replaced_through_seq,
        } => {
            let Some(summary) = summaries.get(summary_seq) else {
                return;
            };
            // 上下文 = 压缩消息 + 边界之后的消息。旧压缩消息的 seq 在日志
            // 尾部、位置却在视图头——按 seq 过滤永远删不掉它（尾部很小被
            // 整段换掉时会复活），取代范围按视图位置解释：旧压缩消息随
            // 下一次压缩一律消隐
            out.retain(|(seq, message)| {
                message.kind() != &MessageKind::Compact && seq > replaced_through_seq
            });
            out.insert(0, (*summary_seq, summary.clone()));
        }
        HistoryAction::Clear => out.clear(),
        HistoryAction::Rewind { target_seq, .. } => {
            let Some(row_idx) = rows.iter().position(|(seq, _)| seq == target_seq) else {
                out.clear();
                return;
            };
            let scoped = actions[..action_idx]
                .iter()
                .filter(|action| action.at_seq <= *target_seq)
                .cloned()
                .collect::<Vec<_>>();
            *out = fold_entries(&rows[..=row_idx], &scoped);
        }
        HistoryAction::RunEnded { .. } => {}
    }
}

/// 压缩边界落在哪：视图里被取代的前 replaced_messages 条，最后一条的 seq。
/// 0 = 只写摘要、不取代任何东西，边界是 -1（重放时原始消息全保留）。
/// None = 要取代的比视图里有的还多：调用方必须拒写，悄悄夹到视图末尾会把
/// 没打算取代的消息折掉
pub(crate) fn replaced_through_seq(
    view: &[(i64, AgentMessage)],
    replaced_messages: usize,
) -> Option<i64> {
    if replaced_messages == 0 {
        return Some(-1);
    }
    view.get(replaced_messages - 1).map(|(seq, _)| *seq)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::message::MessageSender;

    /// 三条消息压缩取代两条：视图 = 摘要 + 边界之后；摘要本身是行，但不作为普通行进视图
    #[test]
    fn compact_keeps_the_summary_and_the_tail_by_seq() {
        let rows = vec![
            (0, AgentMessage::user("m0")),
            (1, AgentMessage::user("m1")),
            (2, AgentMessage::user("m2")),
            (
                3,
                AgentMessage::compact(MessageSender::new(MessageSender::USER), "S"),
            ),
        ];
        let borrowed: Vec<(i64, &AgentMessage)> = rows.iter().map(|(seq, m)| (*seq, m)).collect();
        let view = fold_entries(
            &borrowed,
            &[HistoryActionEntry {
                seq: 0,
                at_seq: 3,
                action: HistoryAction::Compact {
                    summary_seq: 3,
                    replaced_through_seq: 1,
                },
            }],
        );
        let texts: Vec<&str> = view
            .iter()
            .filter_map(|(_, message)| message.text_content())
            .collect();
        assert_eq!(texts, ["S", "m2"]);
        assert_eq!(
            replaced_through_seq(&view, 2),
            Some(view[1].0),
            "再压两条时边界落在 m2 的 seq 上——视图头是摘要，不是磁盘行 0"
        );
        assert_eq!(
            replaced_through_seq(&view, 0),
            Some(-1),
            "0 条 = 只写摘要，重放全保留"
        );
        assert_eq!(
            replaced_through_seq(&view, 3),
            None,
            "取代的比视图有的多：拒写，不夹到末尾"
        );
    }

    /// 环境注入不进视图，但它的 seq 可以是操作的落点；清空之后只剩清空点之后的消息
    #[test]
    fn environment_rows_are_skipped_but_still_anchor_actions() {
        let rows = vec![
            (0, AgentMessage::user("m0")),
            (1, AgentMessage::environment("env")),
        ];
        let borrowed: Vec<(i64, &AgentMessage)> = rows.iter().map(|(seq, m)| (*seq, m)).collect();
        let actions = vec![HistoryActionEntry {
            seq: 0,
            at_seq: 1,
            action: HistoryAction::Clear,
        }];
        assert!(fold_entries(&borrowed, &actions).is_empty());
    }
}
