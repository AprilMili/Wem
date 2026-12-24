//! 事件投影：内核事件与知识库变更换成线上的通知帧，推到连接的发送队列。
//! 两个方向的静态投影见 outbound.rs / inbound.rs。

use std::sync::Arc;

use dashmap::DashMap;

use tokio::sync::broadcast;

use wem_agent::agent::SessionRegistry;
use wem_agent::agent::events::event_stream::SequencedUpdate;
use wem_agent::agent::events::{AgentUpdate, LoopPhase};
use wem_agent_core::agent::runtime::ContextReport;
use wem_agent_core::model::vocabulary::Usage;
use wem_protocol::wire::agent::event::{AgentEvent, AgentStreamEvent, PhaseView, UsageReport};
use wem_protocol::wire::agent::files::FsChangeNotification;
use wem_protocol::wire::agent::session::AgentErrorNotification;
use wem_protocol::wire::knowledge::DocumentChangeNotification;
use wem_protocol::wire::rpc::notifications;

use super::outbound::{
    compact_view, decision_reason_view, delivery_mode_view, inbound_source_view, rule_update_view,
    run_outcome_view, session_metadata_view, used_view, user_question_view,
};
use crate::api::wire::stream::sink::{SendOutcome, WsSink, notify};
use crate::knowledge::{Knowledge, KnowledgeEvent};

// ─── 单条通知的形状 ─────────────────────────────────────────────

/// 这一轮出了问题（启动失败、事件流落后）都经 agent.error 回给客户端
pub(crate) async fn notify_agent_error(
    sink: &WsSink,
    session_id: &str,
    error: String,
) -> SendOutcome {
    notify(
        sink,
        notifications::AGENT_ERROR,
        &AgentErrorNotification {
            session_id: session_id.to_string(),
            error,
        },
    )
    .await
}

/// 推一条当前会话元数据（全量投影：名册 + 队列）。
/// 返回 false = 连接已断，转发任务该退出
pub(crate) async fn push_metadata(
    sessions: &SessionRegistry,
    session_id: &str,
    sink: &WsSink,
) -> bool {
    let Some(session) = sessions.get_session(session_id) else {
        // 会话已不在内存：没有可推的内容，订阅继续等着（它可能被重新装载）
        return true;
    };
    let notification = session_metadata_view(&session.metadata().await);
    !matches!(
        notify(sink, notifications::SESSION_METADATA, &notification).await,
        SendOutcome::Closed
    )
}

// ─── 内核事件 ───────────────────────────────────────────────────

/// 流上的一条内核更新 → 线上的一帧：身份与序号原样带走，事件本体走 agent_event。
/// 内核的 ContextChanged 只说「变了」：占用的分类、预算与压缩状态由这里查一次报告
/// 补上（查不到就没有可报的数，这一帧不发）
pub(crate) async fn agent_stream_event(
    sessions: &SessionRegistry,
    event: &SequencedUpdate,
) -> Option<AgentStreamEvent> {
    let report = match &event.update {
        AgentUpdate::ContextChanged { .. } => {
            match sessions
                .agent_context_report(&event.scope_id, &event.agent_id)
                .await
            {
                Some(Ok(report)) => Some(report),
                Some(Err(error)) => {
                    tracing::warn!(
                        session = %event.scope_id,
                        agent = %event.agent_id,
                        %error,
                        "上下文信号查不到报告，这一帧不发"
                    );
                    return None;
                }
                None => {
                    tracing::warn!(
                        session = %event.scope_id,
                        agent = %event.agent_id,
                        "上下文信号的会话已不在，这一帧不发"
                    );
                    return None;
                }
            }
        }
        _ => None,
    };
    Some(AgentStreamEvent {
        // 线上字段名照旧是 session_id；内核那头叫 scope_id（业务给的关联键）
        session_id: event.scope_id.clone(),
        agent_id: event.agent_id.clone(),
        epoch: event.epoch.clone(),
        seq: event.seq,
        event: agent_event(&event.update, report.as_ref())?,
    })
}

/// 内核事件 → 接口事件：十七档一一对应，逐字段构造（不写 ..）。内核加一种更新、
/// 或给某个变体加字段，这里先编译不过，逼着一起决定线上要不要跟着变。
/// ContextChanged 要带报告（小数字的来源），没有报告就没有这一帧
fn agent_event(update: &AgentUpdate, report: Option<&ContextReport>) -> Option<AgentEvent> {
    Some(match update {
        AgentUpdate::TextDelta { text } => AgentEvent::TextDelta { text: text.clone() },
        AgentUpdate::ThinkingDelta { text } => AgentEvent::ThinkingDelta { text: text.clone() },
        AgentUpdate::InputQueued {
            id,
            text,
            origin,
            delivery,
        } => AgentEvent::InputQueued {
            id: id.clone(),
            text: text.clone(),
            source: inbound_source_view(origin),
            delivery: delivery_mode_view(*delivery),
        },
        AgentUpdate::InputClaimed { id, text, origin } => AgentEvent::InputClaimed {
            id: id.clone(),
            text: text.clone(),
            source: inbound_source_view(origin),
        },
        AgentUpdate::ToolCallBegin { id, name, args } => AgentEvent::ToolCallBegin {
            id: id.clone(),
            name: name.clone(),
            args: args.clone(),
        },
        AgentUpdate::ToolProgress { call_id, text } => AgentEvent::ToolProgress {
            call_id: call_id.clone(),
            text: text.clone(),
        },
        AgentUpdate::ToolCallEnd {
            id,
            result_summary,
            summary,
            is_error,
        } => AgentEvent::ToolCallEnd {
            id: id.clone(),
            result_summary: result_summary.clone(),
            summary: summary.clone(),
            is_error: *is_error,
        },
        AgentUpdate::PermissionRequired {
            approval_id,
            tool_name,
            args,
            message,
            reason,
            suggestions,
        } => AgentEvent::PermissionRequired {
            approval_id: approval_id.clone(),
            tool_name: tool_name.clone(),
            args: args.clone(),
            message: message.clone(),
            reason: decision_reason_view(reason),
            suggestions: suggestions.iter().map(rule_update_view).collect(),
        },
        // 线上用 0 表示「不限圈数」：循环不设步数上限这件事，走这个既有约定出去
        AgentUpdate::StepProgress { step } => AgentEvent::StepProgress {
            step: *step,
            max_steps: 0,
        },
        AgentUpdate::PhaseChanged { phase } => AgentEvent::PhaseChanged {
            phase: phase_view(*phase),
        },
        AgentUpdate::Retry {
            attempt,
            max_attempts,
            delay_ms,
            reason,
        } => AgentEvent::Retry {
            attempt: *attempt,
            max_attempts: *max_attempts,
            delay_ms: *delay_ms,
            reason: reason.clone(),
        },
        AgentUpdate::UsageReported {
            model,
            endpoint,
            report,
        } => AgentEvent::UsageReported {
            model: model.clone(),
            endpoint: endpoint.clone(),
            report: usage_report(report),
        },
        // 小数字从报告取：状态栏的 ctx% 与压缩标记直接用它，不必再查 agent.context
        AgentUpdate::ContextChanged { generation } => {
            let report = report?;
            AgentEvent::ContextChanged {
                generation: *generation,
                used: used_view(&report.used),
                budget_tokens: report.budget_tokens,
                compact: compact_view(report.compact),
            }
        }
        AgentUpdate::SystemNotice { text } => AgentEvent::SystemNotice { text: text.clone() },
        AgentUpdate::UserQuestionRequired {
            questions,
            auto_resolution_ms,
        } => AgentEvent::UserQuestionRequired {
            questions: questions.iter().map(user_question_view).collect(),
            auto_resolution_ms: *auto_resolution_ms,
        },
        AgentUpdate::LoopEnd => AgentEvent::LoopEnd,
        AgentUpdate::RunSettled { outcome } => AgentEvent::RunSettled {
            outcome: run_outcome_view(*outcome),
        },
        AgentUpdate::Error { message } => AgentEvent::Error {
            message: message.clone(),
        },
    })
}

/// 循环阶段 → 线上阶段：八档一一对应
fn phase_view(phase: LoopPhase) -> PhaseView {
    match phase {
        LoopPhase::Initializing => PhaseView::Initializing,
        LoopPhase::PreparingStep => PhaseView::PreparingStep,
        LoopPhase::GeneratingModel => PhaseView::GeneratingModel,
        LoopPhase::ExecutingTools => PhaseView::ExecutingTools,
        LoopPhase::Cancelling => PhaseView::Cancelling,
        LoopPhase::Completed => PhaseView::Completed,
        LoopPhase::Cancelled => PhaseView::Cancelled,
        LoopPhase::Failed => PhaseView::Failed,
    }
}

/// 服务商上报 → 线上形状。两套类型各自独立：provider 决定报什么字段，接口层
/// 决定线上叫什么名字，翻译只在这一处发生。穷尽解构（不带 ..）：provider 加
/// 字段时这里编译不过，逼着一起决定线上要不要跟着加
fn usage_report(usage: &Usage) -> UsageReport {
    let Usage {
        input_tokens,
        output_tokens,
        cached_input_tokens,
        cache_creation_input_tokens,
    } = *usage;
    UsageReport {
        input_tokens,
        output_tokens,
        cached_input_tokens,
        cache_creation_input_tokens,
    }
}

// ─── 知识库变更广播 ─────────────────────────────────────────────

/// 订阅知识库的变更，广播给所有活跃的连接（daemon 启动时启动一次）。
/// 变更只有一个来源，就是知识库（crate::knowledge）：接口处理完一次改动会发一条，
/// 监听扫出磁盘上的变化也会发一条。这里只做转发，不自己判断什么变了。
pub(crate) fn spawn_knowledge_broadcaster(
    knowledge: Arc<Knowledge>,
    connections: Arc<DashMap<usize, WsSink>>,
) {
    tokio::spawn(async move {
        let mut rx = knowledge.subscribe();
        loop {
            match rx.recv().await {
                Ok(event) => match event {
                    KnowledgeEvent::Changed { workspace, doc_id } => {
                        broadcast(
                            &connections,
                            notifications::DOCUMENT_CHANGED,
                            &DocumentChangeNotification { workspace, doc_id },
                        )
                        .await;
                    }
                    KnowledgeEvent::Deleted { workspace, doc_id } => {
                        broadcast(
                            &connections,
                            notifications::DOCUMENT_DELETED,
                            &DocumentChangeNotification { workspace, doc_id },
                        )
                        .await;
                    }
                },
                // 落后是丢帧，不是关闭。丢掉的那几条只是说「这篇变了」，界面重新拉一次就对；
                // 但循环必须活着，退出会让知识库的推送在 daemon 的余生里静默消失
                Err(broadcast::error::RecvError::Lagged(skipped)) => {
                    tracing::warn!(skipped, "知识库广播落后，丢弃部分帧后继续");
                }
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });
}

/// 广播 notification 给所有连接（先收集全部 sink 的副本，不拿着注册表的读锁去等写入）。
async fn broadcast<T: serde::Serialize>(
    connections: &DashMap<usize, WsSink>,
    method: &str,
    params: &T,
) {
    let sinks: Vec<WsSink> = connections
        .iter()
        .map(|entry| entry.value().clone())
        .collect();
    for sink in &sinks {
        let _ = notify(sink, method, params).await;
    }
}

/// 文件树写操作的结果广播给所有连接：只报经 fs.create / fs.rename / fs.delete
/// 做的改动，不监听磁盘——外部改动由客户端刷新树时自己发现。
pub(crate) async fn broadcast_fs_changed(
    connections: &DashMap<usize, WsSink>,
    notification: &FsChangeNotification,
) {
    broadcast(connections, notifications::FS_CHANGED, notification).await;
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;
    use wem_agent::agent::SessionRegistry;
    use wem_agent_core::agent::runtime::{
        CompactStatus, CompactionHistory, ContextReport, UsedTokens,
    };

    use super::{agent_event, usage_report};
    use wem_agent::agent::events::{AgentUpdate, LoopPhase};
    use wem_agent::agent::tools::question::{Question, QuestionOption};
    use wem_agent_core::model::vocabulary::Usage;
    use wem_protocol::wire::agent::event::AgentEvent;

    /// 线上字段名与形状是前端约定：投影之后一个不多一个不少
    #[test]
    fn usage_projection_keeps_the_wire_field_names() {
        let usage = Usage {
            input_tokens: 1_200,
            output_tokens: 300,
            cached_input_tokens: 1_000,
            cache_creation_input_tokens: 40,
        };

        assert_eq!(
            serde_json::to_value(usage_report(&usage)).unwrap(),
            serde_json::json!({
                "input_tokens": 1_200,
                "output_tokens": 300,
                "cached_input_tokens": 1_000,
                "cache_creation_input_tokens": 40,
            })
        );
    }

    /// 用量回报整帧的形状：模型、端点与四个分量；没有占用的字段（那是报告的事）
    #[test]
    fn usage_reported_projects_the_provider_report() {
        let event = agent_event(
            &AgentUpdate::UsageReported {
                model: "deepseek-v4".into(),
                endpoint: Some("auto".into()),
                report: Usage {
                    input_tokens: 1_200,
                    output_tokens: 300,
                    cached_input_tokens: 1_000,
                    cache_creation_input_tokens: 40,
                },
            },
            None,
        )
        .unwrap();

        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["type"], "usage_reported");
        assert_eq!(json["model"], "deepseek-v4");
        assert_eq!(json["endpoint"], "auto");
        assert_eq!(
            json,
            serde_json::json!({
                "type": "usage_reported",
                "model": "deepseek-v4",
                "endpoint": "auto",
                "report": {
                    "input_tokens": 1_200,
                    "output_tokens": 300,
                    "cached_input_tokens": 1_000,
                    "cache_creation_input_tokens": 40,
                },
            })
        );
    }

    /// 上下文信号的小数字从报告取：占用的分类、预算、压缩状态；没有报告就没有这一帧
    #[test]
    fn context_changed_takes_its_numbers_from_the_report() {
        assert!(
            agent_event(&AgentUpdate::ContextChanged { generation: 3 }, None).is_none(),
            "查不到报告就没有可报的数"
        );

        let report = ContextReport {
            step: Some(3),
            budget_tokens: 2_000,
            used: UsedTokens {
                total: 1_000,
                messages: 1_000,
                ..Default::default()
            },
            compact: CompactStatus::Pending,
            recent_usage: Vec::new(),
            segments: Vec::new(),
            history: CompactionHistory::default(),
            warnings: Vec::new(),
            facts: Vec::new(),
        };
        let json = serde_json::to_value(
            agent_event(
                &AgentUpdate::ContextChanged { generation: 3 },
                Some(&report),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "context_changed",
                "generation": 3,
                "used": { "total": 1_000, "system": 0, "environment": 0, "tools": 0, "summary": 0, "messages": 1_000 },
                "budget_tokens": 2_000,
                "compact": "pending",
            })
        );
    }

    /// 提问、阶段、进度三档的线上形状：字段名与取值都照旧
    #[test]
    fn question_phase_and_step_keep_their_wire_shape() {
        let question = Question {
            id: "scope".into(),
            header: "范围".into(),
            question: "改哪一层？".into(),
            detail: None,
            options: vec![QuestionOption {
                label: "内核".into(),
                description: "先动内核".into(),
            }],
            multi_select: false,
        };

        let asked = serde_json::to_value(agent_event(
            &AgentUpdate::UserQuestionRequired {
                questions: vec![question],
                auto_resolution_ms: Some(60_000),
            },
            None,
        ))
        .unwrap();
        assert_eq!(asked["type"], "user_question_required");
        assert_eq!(asked["questions"][0]["id"], "scope");
        assert_eq!(asked["questions"][0]["options"][0]["label"], "内核");
        assert_eq!(asked["auto_resolution_ms"], 60_000);

        let phase = serde_json::to_value(agent_event(
            &AgentUpdate::PhaseChanged {
                phase: LoopPhase::GeneratingModel,
            },
            None,
        ))
        .unwrap();
        assert_eq!(phase["phase"], "streaming_model", "线上叫法照旧");

        let cancelling = serde_json::to_value(agent_event(
            &AgentUpdate::PhaseChanged {
                phase: LoopPhase::Cancelling,
            },
            None,
        ))
        .unwrap();
        assert_eq!(cancelling["phase"], "cancelling", "取消中与枚举同名");

        let step = serde_json::to_value(agent_event(&AgentUpdate::StepProgress { step: 3 }, None))
            .unwrap();
        assert_eq!(step["max_steps"], 0, "0 = 不限圈数");

        assert!(matches!(
            agent_event(&AgentUpdate::LoopEnd, None),
            Some(AgentEvent::LoopEnd)
        ));
    }

    /// 重试事件的线上形状：第几次、上限、要等多久、为什么——header 的阶段行逐项显示
    #[test]
    fn retry_event_keeps_attempt_limit_delay_and_reason() {
        let json = serde_json::to_value(agent_event(
            &AgentUpdate::Retry {
                attempt: 2,
                max_attempts: 5,
                delay_ms: 4_000,
                reason: "API error (status 503): overloaded".into(),
            },
            None,
        ))
        .unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "retry",
                "attempt": 2,
                "max_attempts": 5,
                "delay_ms": 4000,
                "reason": "API error (status 503): overloaded",
            })
        );
    }

    /// 名册落后时的补偿是「重推全量」：客户端收到的是完整投影，不是增量
    #[tokio::test]
    async fn metadata_push_is_full_projection() {
        let data_root = tempfile::tempdir().expect("系统临时目录不可用");
        let sessions = SessionRegistry::new(data_root.path(), data_root.path());
        let session_id = sessions
            .create_session(wem_agent::agent::config::AgentRecord::default())
            .expect("建会话");
        let (sink, mut outbox) = mpsc::channel(4);
        assert!(
            super::push_metadata(&sessions, &session_id, &sink).await,
            "推送应成功"
        );

        let frame = outbox.recv().await.expect("应有一帧");
        let text = match frame {
            axum::extract::ws::Message::Text(text) => text.to_string(),
            _ => panic!("应为文本帧"),
        };
        let value: serde_json::Value = serde_json::from_str(&text).expect("JSON 帧");
        assert_eq!(
            value["method"],
            wem_protocol::wire::rpc::notifications::SESSION_METADATA
        );
        let notification: wem_protocol::wire::agent::session::SessionMetadataNotification =
            serde_json::from_value(value["params"].clone()).expect("元数据可解码");
        assert_eq!(notification.session_id, session_id);
        assert!(
            !notification.roster.main_agent.id.is_empty(),
            "全量含主 agent 行"
        );
    }

    /// fs.changed 的线上形状：method 是协议常量，params 只带 path / kind，
    /// old_path 只在改名时出现
    #[tokio::test]
    async fn fs_changed_broadcast_carries_path_kind_and_old_path_only_when_renamed() {
        use dashmap::DashMap;
        use wem_protocol::wire::agent::files::{FsChangeKind, FsChangeNotification};

        let connections = DashMap::new();
        let (sink, mut outbox) = mpsc::channel(4);
        connections.insert(1, sink);

        super::broadcast_fs_changed(
            &connections,
            &FsChangeNotification {
                path: "L:/proj/b.txt".into(),
                kind: FsChangeKind::Renamed,
                old_path: Some("L:/proj/a.txt".into()),
            },
        )
        .await;

        let axum::extract::ws::Message::Text(text) = outbox.recv().await.expect("应有一帧")
        else {
            panic!("应为文本帧");
        };
        let value: serde_json::Value = serde_json::from_str(text.as_str()).expect("JSON 帧");
        assert_eq!(
            value,
            serde_json::json!({
                "jsonrpc": "2.0",
                "method": wem_protocol::wire::rpc::notifications::FS_CHANGED,
                "params": {
                    "path": "L:/proj/b.txt",
                    "kind": "renamed",
                    "old_path": "L:/proj/a.txt",
                },
            })
        );

        super::broadcast_fs_changed(
            &connections,
            &FsChangeNotification {
                path: "L:/proj/c.txt".into(),
                kind: FsChangeKind::Deleted,
                old_path: None,
            },
        )
        .await;
        let axum::extract::ws::Message::Text(text) = outbox.recv().await.expect("应有一帧")
        else {
            panic!("应为文本帧");
        };
        let value: serde_json::Value = serde_json::from_str(text.as_str()).expect("JSON 帧");
        assert_eq!(
            value["params"],
            serde_json::json!({ "path": "L:/proj/c.txt", "kind": "deleted" }),
            "非改名不带 old_path: {value}"
        );
    }
}
