//! 会话的投影：摘要、会话快照、名册与元数据、回退点、任务输出。
//!
//! 会话快照里的主 agent 走 snapshot::agent_view，队列走 run::queued_input_view。

use wem_agent::agent::sessions::session::{SessionMetadata, SessionView};

use wem_protocol::wire::agent::rewind::{RewindPointKind, RewindPointView};
use wem_protocol::wire::agent::session::{
    ReadinessFindingView, ReadinessLevelView, RosterEntryView, RosterStatus,
    SessionMetadataNotification, SessionRosterView, SessionSnapshot, SessionSummary,
};
use wem_protocol::wire::agent::snapshot::TaskOutputResultView;

use super::run::queued_input_view;
use super::snapshot::agent_view;

// ─── 摘要与会话快照 ─────────────────────────────────────────────

/// 会话摘要 → 线上摘要：五个字段一一对应。
pub(crate) fn session_summary_view(
    summary: &wem_agent::repo::session_repo::SessionSummary,
) -> SessionSummary {
    let wem_agent::repo::session_repo::SessionSummary {
        id,
        title,
        updated_at,
        message_count,
        folder,
    } = summary;
    SessionSummary {
        id: id.clone(),
        title: title.clone(),
        updated_at: updated_at.clone(),
        message_count: *message_count,
        folder: folder.clone(),
    }
}

pub(crate) fn session_view(view: &SessionView) -> SessionSnapshot {
    let SessionView {
        session_id,
        folder,
        roster,
        queued_inputs,
        main_agent,
    } = view;
    SessionSnapshot {
        session_id: session_id.clone(),
        folder: folder.clone(),
        roster: roster_view(roster),
        queued_inputs: queued_inputs.iter().map(queued_input_view).collect(),
        main_agent: agent_view(main_agent),
    }
}

// ─── 名册、元数据与挂起交互 ─────────────────────────────────────

/// 登记条目 → 线上行：字段一一对应，自检发现逐条翻档位。
pub(crate) fn roster_entry_view(
    entry: &wem_agent::agent::sessions::session::RosterEntry,
) -> RosterEntryView {
    let wem_agent::agent::sessions::session::RosterEntry {
        id,
        agent_id,
        name,
        summary,
        status,
        model,
        thinking,
        thinking_levels,
        running_tasks,
        started_at,
        finished_at,
        exit_code,
        readiness,
    } = entry;
    RosterEntryView {
        id: id.clone(),
        agent_id: agent_id.clone(),
        name: name.clone(),
        summary: summary.clone(),
        status: roster_status_view(*status),
        model: model.clone(),
        thinking: super::config::thinking_level_config(thinking.level),
        thinking_source: super::config::thinking_source_view(thinking),
        thinking_levels: thinking_levels
            .iter()
            .map(|level| super::config::thinking_level_config(*level))
            .collect(),
        running_tasks: *running_tasks,
        started_at: started_at.clone(),
        finished_at: finished_at.clone(),
        exit_code: *exit_code,
        readiness: readiness.iter().map(readiness_finding_view).collect(),
    }
}

/// 自检发现 → 线上那条：档位翻过去，话原样带走
fn readiness_finding_view(finding: &wem_agent::agent::assembly::Finding) -> ReadinessFindingView {
    ReadinessFindingView {
        level: readiness_level_view(finding.level),
        message: finding.message.clone(),
    }
}

/// 自检档位：域枚举 → 线上枚举（一一对应）
fn readiness_level_view(level: wem_agent::agent::assembly::Level) -> ReadinessLevelView {
    use wem_agent::agent::assembly::Level as Domain;
    match level {
        Domain::Error => ReadinessLevelView::Error,
        Domain::Warning => ReadinessLevelView::Warning,
    }
}

/// 执行单元状态：域枚举 → 线上枚举（一一对应）
fn roster_status_view(status: wem_agent::agent::sessions::session::RosterStatus) -> RosterStatus {
    use wem_agent::agent::sessions::session::RosterStatus as Domain;
    match status {
        Domain::Idle => RosterStatus::Idle,
        Domain::Running => RosterStatus::Running,
        Domain::WaitingForUser => RosterStatus::WaitingForUser,
        Domain::Cancelling => RosterStatus::Cancelling,
        Domain::Hibernated => RosterStatus::Hibernated,
        Domain::Done => RosterStatus::Done,
        Domain::Failed => RosterStatus::Failed,
        Domain::Cancelled => RosterStatus::Cancelled,
        Domain::TimedOut => RosterStatus::TimedOut,
    }
}

/// 名册 → 线上名册：主 agent、子 agent、后台任务三组行各自逐行翻。
pub(crate) fn roster_view(
    roster: &wem_agent::agent::sessions::session::SessionRoster,
) -> SessionRosterView {
    let wem_agent::agent::sessions::session::SessionRoster {
        main_agent,
        sub_agents,
        tasks,
    } = roster;
    SessionRosterView {
        main_agent: roster_entry_view(main_agent),
        sub_agents: sub_agents.iter().map(roster_entry_view).collect(),
        tasks: tasks.iter().map(roster_entry_view).collect(),
    }
}

/// 会话元数据 → 线上通知：名册翻过去，队列原样带走。
pub(crate) fn session_metadata_view(metadata: &SessionMetadata) -> SessionMetadataNotification {
    let SessionMetadata {
        session_id,
        roster,
        queued_inputs,
    } = metadata;
    SessionMetadataNotification {
        session_id: session_id.clone(),
        roster: roster_view(roster),
        queued_inputs: queued_inputs.iter().map(queued_input_view).collect(),
    }
}

// ─── 任务输出与回退点 ───────────────────────────────────────────

/// 任务输出读取 → 线上形状。内核用 None 说「这次没读到内容」（首拉时来源
/// 还是空的），线上用 has_output 带同一件事：界面据此保持空态，不追加占位
pub(crate) fn task_output_view(output: Option<&str>) -> TaskOutputResultView {
    TaskOutputResultView {
        output: output.unwrap_or_default().to_string(),
        has_output: output.is_some(),
    }
}

/// 回退点：六个字段一一对应
pub(crate) fn rewind_point_view(
    point: &wem_agent::repo::session_repo::RewindPoint,
) -> RewindPointView {
    let wem_agent::repo::session_repo::RewindPoint {
        id,
        kind,
        created_at,
        label,
        snapshot_point,
        files,
    } = point;
    RewindPointView {
        id: id.clone(),
        kind: match kind {
            wem_agent::repo::session_repo::RewindPointKind::UserMessage => {
                RewindPointKind::UserMessage
            }
            wem_agent::repo::session_repo::RewindPointKind::AssistantMessage => {
                RewindPointKind::AssistantMessage
            }
        },
        created_at: created_at.clone(),
        label: label.clone(),
        snapshot_point: snapshot_point.clone(),
        files: files.clone(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    /// 名册行的自检发现原样出线：档位一一对应、话不变；没有发现就是空表
    #[test]
    fn a_roster_row_carries_its_readiness_findings_to_the_wire() {
        use wem_agent::agent::assembly::{Finding, Level};
        use wem_agent::agent::config::{EffectiveThinking, ThinkingLayer};
        use wem_agent::agent::sessions::session::{RosterEntry, RosterStatus as DomainStatus};
        use wem_agent_core::model::ThinkingLevel;

        let entry = |readiness, thinking, thinking_levels| RosterEntry {
            id: "main".to_string(),
            agent_id: Some("main".to_string()),
            name: String::new(),
            summary: String::new(),
            status: DomainStatus::Idle,
            model: "glm-5.3".to_string(),
            thinking,
            thinking_levels,
            running_tasks: 0,
            started_at: None,
            finished_at: None,
            exit_code: None,
            readiness,
        };
        let findings = vec![
            Finding {
                level: Level::Error,
                message: "工作目录 /x 不存在".to_string(),
            },
            Finding {
                level: Level::Warning,
                message: "工具来源 mcp:github 没连上".to_string(),
            },
        ];
        let supported = vec![
            ThinkingLevel::Off,
            ThinkingLevel::Medium,
            ThinkingLevel::High,
        ];

        let value = serde_json::to_value(super::roster_entry_view(&entry(
            findings,
            EffectiveThinking {
                requested: ThinkingLevel::Medium,
                level: ThinkingLevel::Medium,
                layer: ThinkingLayer::Global,
            },
            supported.clone(),
        )))
        .expect("可序列化");
        let clamped = serde_json::to_value(super::roster_entry_view(&entry(
            Vec::new(),
            EffectiveThinking {
                requested: ThinkingLevel::High,
                level: ThinkingLevel::Medium,
                layer: ThinkingLayer::Session,
            },
            supported,
        )))
        .expect("可序列化");
        assert_eq!(
            value,
            json!({
                "id": "main",
                "agent_id": "main",
                "name": "",
                "summary": "",
                "status": "idle",
                "model": "glm-5.3",
                "thinking": "medium",
                "thinking_source": "global",
                "thinking_levels": ["off", "medium", "high"],
                "running_tasks": 0,
                "started_at": null,
                "finished_at": null,
                "exit_code": null,
                "readiness": [
                    { "level": "error", "message": "工作目录 /x 不存在" },
                    { "level": "warning", "message": "工具来源 mcp:github 没连上" },
                ],
            })
        );
        assert!(
            clamped["thinking_source"] == json!("clamped")
                && clamped["thinking"] == json!("medium")
                && clamped["thinking_levels"] == json!(["off", "medium", "high"])
                && clamped["readiness"].as_array().is_some_and(Vec::is_empty),
            "被夹的档照实出线、没有发现就是空表：{clamped}"
        );
    }
}
