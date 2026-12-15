//! 审批窗口 —— 要用户点头的调用依次问、依次执行；取消 / 超时 / 断线按拒绝。

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;

use crate::agent::events::AgentUpdate;
use crate::agent::permission::ApprovalDecision;
use crate::agent::runtime::{AgentRunState, ApprovalRequest, PendingInteraction, QuestionRequest};
use crate::agent::tools::question::{Question, QuestionReply, QuestionResolution};
use crate::agent::tools::{AgentToolSet, EventSink, ToolResult};

use super::ClearedCall;
use super::ToolCallOutcome;
use super::ToolGate;
use super::judge::{CandidateCall, Scheduled};

impl ToolGate {
    pub(super) async fn run_asking(
        &self,
        scheduled: &[Scheduled<'_>],
        tool_set: &AgentToolSet,
        working_dir: &std::path::Path,
        scope_id: &str,
        results: &mut Vec<ToolCallOutcome>,
    ) {
        for item in scheduled {
            if self.cancel.is_cancelled() {
                break;
            }
            if let Scheduled::Ask { call, ask } = item {
                results.push(
                    self.ask_then_run(call, ask, tool_set, working_dir, scope_id)
                        .await,
                );
            }
        }
    }

    /// 第二步的等待面（单个调用）：等审批、落规则、取凭据、执行
    pub(super) async fn ask_then_run(
        &self,
        call: &CandidateCall<'_>,
        ask: &super::judge::AskPrompt,
        tool_set: &AgentToolSet,
        working_dir: &std::path::Path,
        scope_id: &str,
    ) -> ToolCallOutcome {
        // 要问的三件事随 Ask 载荷带下来，随事件广播给客户端呈现
        let message = ask.message.clone();
        let reason = ask.reason.clone();
        let suggestions = ask.suggestions.clone();

        let approval_id = uuid::Uuid::new_v4().simple().to_string();
        let (approval_tx, approval_rx) = tokio::sync::oneshot::channel::<ApprovalDecision>();
        // 挂起、等、超时/取消兜底、清槽全在 suspend 里；审批的兜底语义是拒绝
        let Some(approval) = suspend(
            &self.runtime,
            &self.deps.sink,
            &self.cancel,
            APPROVAL_WINDOW,
            PendingInteraction::Approval {
                request: ApprovalRequest {
                    approval_id: approval_id.clone(),
                    tool_name: call.name().to_string(),
                    args: call.args.clone(),
                    message: message.clone(),
                    reason: reason.clone(),
                    suggestions: suggestions.clone(),
                },
                reply: approval_tx,
            },
            approval_rx,
            AgentUpdate::PermissionRequired {
                approval_id,
                tool_name: call.name().to_string(),
                args: call.args.clone(),
                message,
                reason,
                suggestions,
            },
            || ApprovalDecision::Deny,
        )
        .await
        else {
            return ToolCallOutcome::refused(
                call.call.id.clone(),
                call.name().to_string(),
                call.footprint.clone(),
                ToolResult::error("Another tool approval is already pending"),
                format!("{} 审批冲突（已有挂起审批）", call.name()),
            );
        };

        // 落规则并取凭据：AllowAlways 与 DenyAlways 生效，AllowOnce 与 Deny 没有
        // 规则副作用；只有允许的两档拿到凭据
        let clearance = self.permission.lock().await.apply_approval(&approval);
        let Some(clearance) = clearance else {
            return ToolCallOutcome::refused(
                call.call.id.clone(),
                call.name().to_string(),
                call.footprint.clone(),
                ToolResult::denied(format!("Permission denied for tool: {}", call.name())),
                format!("工具 {} 被用户拒绝", call.name()),
            );
        };

        let cleared = ClearedCall {
            clearance,
            entry: call.entry,
            id: call.call.id.clone(),
            args: call.args.clone(),
            note: call.note.clone(),
            footprint: call.footprint.clone(),
        };
        self.run_cleared(&cleared, tool_set, working_dir, scope_id)
            .await
    }
}

/// 审批窗口：用户离开座位时挂起的调用不能永远占着运行（等不到就按拒绝收尾）
const APPROVAL_WINDOW: Duration = Duration::from_secs(120);

/// 提问窗口（用户可能离开很久）：引擎侧只做长兜底，短超时归 UI 的自动解决
const QUESTION_WINDOW: Duration = Duration::from_secs(600);

/// 挂起一次交互并等回复。机械动作只写一份：占槽（已占 = None，调用方按冲突处理）
/// → 广播事件 → 等 → 取消 / 超时 / 通道关闭落到 `fallback` → 清槽、条件复位。
/// 两条调用方的语义差异只在 `fallback`：审批按拒绝（fail-safe），提问按放弃
async fn suspend<T>(
    runtime: &Arc<Mutex<crate::agent::runtime::AgentRuntime>>,
    sink: &Arc<dyn EventSink>,
    cancel: &tokio_util::sync::CancellationToken,
    window: Duration,
    interaction: PendingInteraction,
    reply: tokio::sync::oneshot::Receiver<T>,
    notice: AgentUpdate,
    fallback: impl Fn() -> T,
) -> Option<T> {
    {
        let mut rt = runtime.lock().await;
        rt.pending_interaction.claim(interaction)?;
        rt.set_state(AgentRunState::WaitingForUser);
    }
    sink.emit(notice).await;
    let value = tokio::select! {
        _ = cancel.cancelled() => fallback(),
        received = tokio::time::timeout(window, reply) => match received {
            Ok(Ok(value)) => value,
            _ => fallback(),
        },
    };
    {
        let mut rt = runtime.lock().await;
        rt.pending_interaction.release();
        if rt.state() == AgentRunState::WaitingForUser {
            rt.set_state(AgentRunState::Running);
        }
    }
    Some(value)
}

/// AskSink 的 runtime 实现（ask_user 的等待端）：与审批
///（ask_then_run）同构——挂起槽 + 事件广播 + select 等待。
/// 引擎侧兜底（取消 / 窗口到点 / 通道关闭）按「放弃」返回（无安全含义，
/// 与审批的 fail-safe Deny 不同）
pub(super) struct LoopAskSink {
    pub(super) runtime: Arc<Mutex<crate::agent::runtime::AgentRuntime>>,
    pub(super) sink: Arc<dyn EventSink>,
    pub(super) cancel: tokio_util::sync::CancellationToken,
}

/// 引擎侧放弃的回执：这些收尾都不是用户的选择，不能标成「用户作答」——
/// 模型据此保守处理，历史上也看得出「没人答」而不是「答了空」
fn dismissed_reply() -> QuestionReply {
    QuestionReply {
        answers: Vec::new(),
        resolution: QuestionResolution::Dismissed,
    }
}

#[async_trait::async_trait]
impl crate::agent::tools::AskSink for LoopAskSink {
    async fn ask(
        &self,
        questions: Vec<Question>,
        auto_resolution_ms: Option<u64>,
    ) -> QuestionReply {
        let (tx, rx) = tokio::sync::oneshot::channel::<QuestionReply>();
        // auto_resolution_ms 交给客户端：非阻塞问题到点由 UI 用「推荐项 / 最佳判断」
        // 自动解决（可被用户的任何输入打断）。引擎侧只做长兜底超时
        let reply = suspend(
            &self.runtime,
            &self.sink,
            &self.cancel,
            QUESTION_WINDOW,
            PendingInteraction::Question {
                reply: tx,
                request: QuestionRequest {
                    questions: questions.clone(),
                    auto_resolution_ms,
                },
            },
            rx,
            AgentUpdate::UserQuestionRequired {
                questions,
                auto_resolution_ms,
            },
            dismissed_reply,
        )
        .await;
        // 已有挂起交互（审批或另一提问）不排队：按放弃返回，模型可稍后重试
        reply.unwrap_or_else(dismissed_reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::context::{ContextPolicy, ContextProjector};
    use crate::agent::events::event_stream::AgentEventStream;
    use crate::agent::runtime::{AgentRuntime, ExecutionResources, RuntimeDeps};
    use crate::agent::tools::ToolRegistry;
    use crate::agent::tools::tool_stats::AgentStats;
    use crate::tests::NoCompaction;

    struct NoHistory;

    impl crate::agent::tools::HistoryQuerySource for NoHistory {
        fn search(
            &self,
            _: crate::agent::tools::HistoryQuery,
        ) -> Result<Vec<crate::agent::tools::HistorySearchHit>, String> {
            Ok(Vec::new())
        }
    }

    async fn runtime() -> Arc<Mutex<AgentRuntime>> {
        let deps = RuntimeDeps {
            router: Arc::new(crate::tests::TestRouter::empty()),
            compact_provider: None,
            working_dir: std::env::temp_dir(),
            budget_tokens: None,
            allowed_tools: Vec::new(),
            system_prompt_override: None,
            tools: Arc::new(ToolRegistry::new()),
            globals: Arc::new(crate::tests::TestGlobals::new()),
            execution: Arc::new(ExecutionResources::new_for_test()),
            artifact_store: Arc::new(crate::tests::TestArtifactStore),
            edit_snapshots: Arc::new(crate::tests::TestEditSnapshots),
            stats: Arc::new(AgentStats::new()),
            sink: Arc::new(AgentEventStream::new("test-session", "main")),
            projector: Arc::new(ContextProjector),
            transform: Arc::new(NoCompaction),
            compaction: Arc::new(crate::agent::context::compaction::ThresholdStrategy),
            surface: Arc::new(crate::tests::AllToolsSurface),
            prompt: Arc::new(crate::tests::TestPrompt::default()),
            probe: Arc::new(crate::tests::TestProbe),
            sensitive_files: Vec::new(),
            persist_fn: Arc::new(|_| Ok(())),
            input_persist_fn: Arc::new(|_| Ok(())),
            history: Arc::new(NoHistory),
        };
        Arc::new(Mutex::new(AgentRuntime::new(
            crate::agent::runtime::AgentRuntimeInit {
                kind: crate::agent::AgentKind::Main,
                id: "main".to_string(),
                parent: None,
                context_policy: None,
                window: None,
                permission: None,
                global_policy: ContextPolicy::default(),
                initial_context: Vec::new(),
                scope_cancel: tokio_util::sync::CancellationToken::new(),
                deps,
            },
        )))
    }

    async fn question_slot() -> PendingInteraction {
        let (tx, _rx) = tokio::sync::oneshot::channel::<QuestionReply>();
        PendingInteraction::Question {
            reply: tx,
            request: QuestionRequest {
                questions: Vec::new(),
                auto_resolution_ms: None,
            },
        }
    }

    /// 取消：按 fallback（审批=拒绝）收尾，槽清空、状态复位
    #[tokio::test]
    async fn cancel_falls_back_and_clears_the_slot() {
        let runtime = runtime().await;
        let cancel = tokio_util::sync::CancellationToken::new();
        cancel.cancel();
        let (_tx, rx) = tokio::sync::oneshot::channel::<ApprovalDecision>();
        let sink: Arc<dyn EventSink> = Arc::new(AgentEventStream::new("test-session", "main"));
        let outcome = suspend(
            &runtime,
            &sink,
            &cancel,
            Duration::from_secs(60),
            question_slot().await,
            rx,
            AgentUpdate::UserQuestionRequired {
                questions: Vec::new(),
                auto_resolution_ms: None,
            },
            || ApprovalDecision::Deny,
        )
        .await;
        assert!(
            matches!(outcome, Some(ApprovalDecision::Deny)),
            "取消按拒绝"
        );
        let rt = runtime.lock().await;
        assert!(!rt.pending_interaction.is_pending(), "槽要清空");
        assert_eq!(rt.state(), AgentRunState::Running, "状态复位");
    }

    /// 超时：窗口到点走 fallback（提问=放弃）
    #[tokio::test]
    async fn timeout_falls_back_to_the_callers_semantics() {
        let runtime = runtime().await;
        let cancel = tokio_util::sync::CancellationToken::new();
        let (_tx, rx) = tokio::sync::oneshot::channel::<QuestionReply>();
        let sink: Arc<dyn EventSink> = Arc::new(AgentEventStream::new("test-session", "main"));
        let outcome = suspend(
            &runtime,
            &sink,
            &cancel,
            Duration::from_millis(1),
            question_slot().await,
            rx,
            AgentUpdate::UserQuestionRequired {
                questions: Vec::new(),
                auto_resolution_ms: None,
            },
            dismissed_reply,
        )
        .await;
        let reply = outcome.expect("窗口到点仍应有回执");
        assert_eq!(reply.resolution, QuestionResolution::Dismissed);
        let rt = runtime.lock().await;
        assert!(!rt.pending_interaction.is_pending(), "槽要清空");
    }

    /// 槽已占：挂起直接返回 None，调用方按冲突处理，原槽不被覆盖
    #[tokio::test]
    async fn occupied_slot_is_a_conflict_not_a_queue() {
        let runtime = runtime().await;
        runtime
            .lock()
            .await
            .pending_interaction
            .claim(question_slot().await)
            .expect("槽空着");
        let cancel = tokio_util::sync::CancellationToken::new();
        let (_tx, rx) = tokio::sync::oneshot::channel::<QuestionReply>();
        let sink: Arc<dyn EventSink> = Arc::new(AgentEventStream::new("test-session", "main"));
        let outcome = suspend(
            &runtime,
            &sink,
            &cancel,
            Duration::from_secs(60),
            question_slot().await,
            rx,
            AgentUpdate::UserQuestionRequired {
                questions: Vec::new(),
                auto_resolution_ms: None,
            },
            dismissed_reply,
        )
        .await;
        assert!(outcome.is_none(), "已有挂起时返回 None");
        assert!(
            runtime.lock().await.pending_interaction.is_pending(),
            "原槽不被覆盖"
        );
    }
}
