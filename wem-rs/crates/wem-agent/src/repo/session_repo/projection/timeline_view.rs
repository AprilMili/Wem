//! 展示视图：界面时间线（应用清空与回退边界，保留压缩边界和原始消息序号）

use wem_db::{RepoError, SessionStore};

use crate::agent::message::MessageKind;
use crate::agent::storage::history::{HistoryAction, HistoryActionEntry};

use super::log::{LoadedMessage, load_actions, load_messages};

/// 客户端时间线：应用清空与回退边界，保留压缩边界和原始消息序号。
pub fn timeline_rows(
    store: &dyn SessionStore,
    agent_id: &str,
) -> Result<Vec<LoadedMessage>, RepoError> {
    let rows = load_messages(store, agent_id)?;
    let actions = load_actions(store, agent_id)?;
    Ok(display_message_rows(&rows, &actions))
}

/// 展示视图：保留原始 AgentMessage，但应用清空与回退边界；压缩只影响模型视图。
fn display_message_rows(
    rows: &[LoadedMessage],
    actions: &[HistoryActionEntry],
) -> Vec<LoadedMessage> {
    display_rows(rows, actions).into_iter().cloned().collect()
}

pub(super) fn display_rows<'a>(
    rows: &'a [LoadedMessage],
    actions: &[HistoryActionEntry],
) -> Vec<&'a LoadedMessage> {
    let mut out: Vec<&LoadedMessage> = Vec::new();
    let mut action_idx = 0;
    let first_seq = rows.first().map_or(i64::MAX, |row| row.seq);
    while action_idx < actions.len() && actions[action_idx].at_seq < first_seq {
        apply_action_to_display(&mut out, &actions[action_idx]);
        action_idx += 1;
    }
    for row in rows {
        if row.message.kind() != &MessageKind::Environment
            && row.message.kind() != &MessageKind::Compact
        {
            out.push(row);
        }
        while action_idx < actions.len() && actions[action_idx].at_seq == row.seq {
            apply_action_to_display(&mut out, &actions[action_idx]);
            action_idx += 1;
        }
    }
    while action_idx < actions.len() {
        apply_action_to_display(&mut out, &actions[action_idx]);
        action_idx += 1;
    }
    out
}

fn apply_action_to_display(out: &mut Vec<&LoadedMessage>, action: &HistoryActionEntry) {
    match &action.action {
        HistoryAction::Clear => out.clear(),
        HistoryAction::Rewind { target_seq, .. } => {
            out.truncate(
                out.iter()
                    .position(|row| row.seq == *target_seq)
                    .map_or(0, |index| index + 1),
            );
        }
        HistoryAction::Compact { .. } | HistoryAction::RunEnded { .. } => {}
    }
}
