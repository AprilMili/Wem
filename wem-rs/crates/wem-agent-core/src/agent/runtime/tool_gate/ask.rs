//! 审批窗口 —— 要用户点头的调用依次问、依次执行；取消 / 超时 / 断线按拒绝。

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;

use crate::agent::events::AgentUpdate;
use crate::agent::permission::{ApprovalDecision, Decision, DecisionReason};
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
            if let Scheduled::Ask { call } = item {
                results.push(
                    self.ask_then_run(call, tool_set, working_dir, scope_id)
                        .await,
                );
            }
        }
    }

    /// 第二步的等待面（单个调用）：等审批、落规则、取凭据、执行
    pub(super) async fn ask_then_run(
        &self,
        call: &CandidateCall<'_>,
        tool_set: &AgentToolSet,
        working_dir: &std::path::Path,
        scope_id: &str,
    ) -> ToolCallOutcome {
        // 从 Ask 决策取出说明、原因与建议，随事件广播给客户端呈现
        let (message, reason, suggestions) = match &call.decision {
            Decision::Ask {
                message,
                reason,
                suggestions,
            } => (message.clone(), reason.clone(), suggestions.clone()),
            // 不是 Ask 的调用不该走到这里
            _ => ("需要确认".to_string(), DecisionReason::Default, Vec::new()),
        };

        let approval_id = uuid::Uuid::new_v4().simple().to_string();
        let (approval_tx, approval_rx) = tokio::sync::oneshot::channel::<ApprovalDecision>();
        {
            let mut runtime = self.runtime.lock().await;
            if runtime.pending_interaction.is_some() {
                return ToolCallOutcome::refused(
                    call.call.id.clone(),
                    call.name().to_string(),
                    call.footprint.clone(),
                    ToolResult::error("Another tool approval is already pending"),
                    format!("{} 审批冲突（已有挂起审批）", call.name()),
                );
            }
            runtime.pending_interaction = Some(PendingInteraction::Approval {
                request: ApprovalRequest {
                    approval_id: approval_id.clone(),
                    tool_name: call.name().to_string(),
                    args: call.args.clone(),
                    message: message.clone(),
                    reason: reason.clone(),
                    suggestions: suggestions.clone(),
                },
                reply: approval_tx,
            });
            runtime.set_state(AgentRunState::WaitingForUser);
        }

        self.deps
            .sink
            .emit(AgentUpdate::PermissionRequired {
                approval_id,
                tool_name: call.name().to_string(),
                args: call.args.clone(),
                message,
                reason,
                suggestions,
            })
            .await;

        // 等用户点头。取消、超时、通道关闭一律当作拒绝
        let approval: ApprovalDecision = tokio::select! {
            _ = self.cancel.cancelled() => ApprovalDecision::Deny,
            received = tokio::time::timeout(APPROVAL_WINDOW, approval_rx) => match received {
                Ok(Ok(decision)) => decision,
                _ => ApprovalDecision::Deny,
            },
        };

        {
            let mut runtime = self.runtime.lock().await;
            runtime.pending_interaction = None;
            if runtime.state == AgentRunState::WaitingForUser {
                runtime.set_state(AgentRunState::Running);
            }
        }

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
        {
            let mut rt = self.runtime.lock().await;
            // 已有挂起交互（审批或另一提问）不排队：按放弃返回，模型可稍后重试
            if rt.pending_interaction.is_some() {
                return dismissed_reply();
            }
            rt.pending_interaction = Some(PendingInteraction::Question {
                reply: tx,
                request: QuestionRequest {
                    questions: questions.clone(),
                    auto_resolution_ms,
                },
            });
            rt.set_state(AgentRunState::WaitingForUser);
        }
        // auto_resolution_ms 交给客户端：非阻塞问题到点由 UI 用「推荐项 / 最佳判断」
        // 自动解决（可被用户的任何输入打断）。引擎侧只做长兜底超时
        self.sink
            .emit(AgentUpdate::UserQuestionRequired {
                questions,
                auto_resolution_ms,
            })
            .await;

        // 10 分钟窗口（用户可能离开很久）；取消/超时/通道关闭一律按放弃
        let reply = tokio::select! {
            _ = self.cancel.cancelled() => None,
            recv = tokio::time::timeout(Duration::from_secs(600), rx) => recv.ok().and_then(|r| r.ok()),
        };
        {
            let mut rt = self.runtime.lock().await;
            rt.pending_interaction = None;
            if rt.state == AgentRunState::WaitingForUser {
                rt.set_state(AgentRunState::Running);
            }
        }
        reply.unwrap_or_else(dismissed_reply)
    }
}
