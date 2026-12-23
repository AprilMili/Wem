//! 挂起交互槽 —— 同一时刻只挂一个审批或提问。
//!
//! 置位/复位与「槽被占」的判断收在这里；suspend 原语与业务侧的答复路径都经它，
//! 不直接摸字段。答复的机械动作只有这一份：命中 → 取走 → 等用户的运行态复位 →
//! 送回执

use super::agent::{AgentRunState, AgentRuntime, PendingInteraction};
use crate::agent::permission::ApprovalDecision;
use crate::agent::tools::question::{QuestionReply, QuestionResolution};

/// 交互回执的失败：槽里没有这一条，或等待端已经不在
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum InteractionError {
    #[error("No pending approval")]
    NoPendingApproval,
    #[error("No pending question")]
    NoPendingQuestion,
    #[error("Interaction channel closed")]
    ChannelClosed,
}

#[derive(Default)]
pub struct InteractionSlot(Option<PendingInteraction>);

impl InteractionSlot {
    /// 占槽：已占则返回 None（调用方按冲突处理），否则把交互挂上去
    pub fn claim(&mut self, interaction: PendingInteraction) -> Option<()> {
        if self.0.is_some() {
            return None;
        }
        self.0 = Some(interaction);
        Some(())
    }

    pub fn release(&mut self) -> Option<PendingInteraction> {
        self.0.take()
    }

    pub fn is_pending(&self) -> bool {
        self.0.is_some()
    }

    pub fn view(&self) -> Option<&PendingInteraction> {
        self.0.as_ref()
    }

    /// 取走 approval_id 完全相等的那条审批；槽里是别的（别的审批 / 提问 / 空）
    /// 原样放回——回执只认自己那一条，不顺手清掉别人挂的
    fn take_approval(
        &mut self,
        approval_id: &str,
    ) -> Option<tokio::sync::oneshot::Sender<ApprovalDecision>> {
        match self.0.take() {
            Some(PendingInteraction::Approval { request, reply })
                if request.approval_id == approval_id =>
            {
                Some(reply)
            }
            other => {
                self.0 = other;
                None
            }
        }
    }

    /// 取走槽里的提问；槽里是别的原样放回
    fn take_question(&mut self) -> Option<tokio::sync::oneshot::Sender<QuestionReply>> {
        match self.0.take() {
            Some(PendingInteraction::Question { reply, .. }) => Some(reply),
            other => {
                self.0 = other;
                None
            }
        }
    }
}

// ─── 回执 ──────────────────────────────────────────────────────────────

impl AgentRuntime {
    /// 审批回执：只命中 approval_id 完全相等的审批槽。命中后取出、等用户的运行态
    /// 复位、送出决定。送不出去时槽已取走、状态已复位——等待端不在了，留着槽没人来取
    pub fn resolve_approval(
        &mut self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<(), InteractionError> {
        let reply = self
            .pending_interaction
            .take_approval(approval_id)
            .ok_or(InteractionError::NoPendingApproval)?;
        self.resume_after_interaction();
        reply
            .send(decision)
            .map_err(|_| InteractionError::ChannelClosed)
    }

    /// 提问回执：只看提问槽。结束原因是「放弃」时送不出去不算错：等待端已不在
    ///（窗口到点 / 取消）时它本来就按放弃收尾，用户的决定没丢；作答送不出去才报
    pub fn resolve_question(&mut self, reply: QuestionReply) -> Result<(), InteractionError> {
        let answer = self
            .pending_interaction
            .take_question()
            .ok_or(InteractionError::NoPendingQuestion)?;
        self.resume_after_interaction();
        let dismissed = reply.resolution == QuestionResolution::Dismissed;
        if answer.send(reply).is_err() && !dismissed {
            return Err(InteractionError::ChannelClosed);
        }
        Ok(())
    }

    /// 挂起结束（回执收了 / 超时 / 取消）：等用户的运行态回到运行，别的状态不动
    pub(crate) fn resume_after_interaction(&mut self) {
        if self.state() == AgentRunState::WaitingForUser {
            self.set_state(AgentRunState::Running);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::agent::permission::DecisionReason;
    use crate::agent::runtime::agent::{ApprovalRequest, QuestionRequest};
    use crate::agent::runtime::component_set::ComponentSet;
    use crate::agent::tools::question::{QuestionReply, QuestionResolution};

    use super::*;

    /// 最小 runtime：回执只碰槽与运行态，不必真起 provider / 工具
    fn runtime() -> AgentRuntime {
        crate::tests::test_runtime(
            ComponentSet::new(
                Arc::new(crate::tests::TestSelector::empty()),
                Arc::new(crate::tests::TestContextFactory),
                Arc::new(crate::tests::TestPrompt::default()),
            ),
            &std::env::temp_dir(),
        )
    }

    fn approval(
        approval_id: &str,
        reply: tokio::sync::oneshot::Sender<ApprovalDecision>,
    ) -> PendingInteraction {
        PendingInteraction::Approval {
            request: ApprovalRequest {
                approval_id: approval_id.to_string(),
                tool_name: "read_file".to_string(),
                args: serde_json::json!({}),
                message: String::new(),
                reason: DecisionReason::SafetyCheck {
                    reason: "探针".to_string(),
                },
                suggestions: Vec::new(),
            },
            reply,
        }
    }

    fn question(reply: tokio::sync::oneshot::Sender<QuestionReply>) -> PendingInteraction {
        PendingInteraction::Question {
            reply,
            request: QuestionRequest {
                questions: Vec::new(),
                auto_resolution_ms: None,
            },
        }
    }

    fn reply_with(resolution: QuestionResolution) -> QuestionReply {
        QuestionReply {
            answers: Vec::new(),
            resolution,
        }
    }

    /// 挂起一条审批，运行态置成等用户：回执用例的共同起点
    fn suspend_approval(
        rt: &mut AgentRuntime,
        approval_id: &str,
    ) -> tokio::sync::oneshot::Receiver<ApprovalDecision> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        rt.pending_interaction
            .claim(approval(approval_id, tx))
            .expect("槽空着");
        rt.set_state(AgentRunState::WaitingForUser);
        rx
    }

    /// 命中：id 完全相等的那条被取走、决定送到等待端、运行态回到 Running、槽清空
    #[tokio::test]
    async fn a_matching_approval_is_taken_sent_and_the_run_resumes() {
        let mut rt = runtime();
        let rx = suspend_approval(&mut rt, "approval-1");

        rt.resolve_approval("approval-1", ApprovalDecision::AllowOnce)
            .expect("命中挂起的审批");

        assert!(
            matches!(rx.await, Ok(ApprovalDecision::AllowOnce)),
            "决定原样送到等待端"
        );
        assert_eq!(rt.state(), AgentRunState::Running, "等用户的运行态复位");
        assert!(!rt.pending_interaction.is_pending(), "槽已取走");
    }

    /// 没命中：id 不相等、槽里是提问、槽空着都报 NoPendingApproval，原槽原样留着
    #[tokio::test]
    async fn a_mismatched_approval_leaves_the_slot_untouched() {
        let mut rt = runtime();
        let _rx = suspend_approval(&mut rt, "approval-1");
        assert_eq!(
            rt.resolve_approval("approval-2", ApprovalDecision::Deny),
            Err(InteractionError::NoPendingApproval)
        );
        assert!(
            matches!(
                rt.pending_interaction.view(),
                Some(PendingInteraction::Approval { request, .. }) if request.approval_id == "approval-1"
            ),
            "别人挂的审批不被顺手清掉"
        );
        assert_eq!(
            rt.state(),
            AgentRunState::WaitingForUser,
            "没命中不动运行态"
        );

        rt.pending_interaction.release();
        rt.pending_interaction
            .claim(question(tokio::sync::oneshot::channel().0))
            .expect("槽空着");
        assert_eq!(
            rt.resolve_approval("approval-1", ApprovalDecision::Deny),
            Err(InteractionError::NoPendingApproval),
            "槽里是提问时审批回执不命中"
        );
        assert!(
            matches!(
                rt.pending_interaction.view(),
                Some(PendingInteraction::Question { .. })
            ),
            "提问留在槽里"
        );

        rt.pending_interaction.release();
        assert_eq!(
            rt.resolve_approval("approval-1", ApprovalDecision::Deny),
            Err(InteractionError::NoPendingApproval)
        );
    }

    /// 提问回执只看提问槽：槽里挂着审批时报 NoPendingQuestion，审批不被清掉
    #[tokio::test]
    async fn a_question_receipt_never_takes_an_approval() {
        let mut rt = runtime();
        let _rx = suspend_approval(&mut rt, "approval-1");

        assert_eq!(
            rt.resolve_question(reply_with(QuestionResolution::Answered)),
            Err(InteractionError::NoPendingQuestion)
        );
        assert!(
            matches!(
                rt.pending_interaction.view(),
                Some(PendingInteraction::Approval { .. })
            ),
            "审批留在槽里等它自己的回执"
        );
        assert_eq!(rt.state(), AgentRunState::WaitingForUser, "运行态不动");
    }

    /// 等待端已关：送不出去报 ChannelClosed；槽照样取走、状态照样复位——
    /// 等待端不在了，留着槽没人来取
    #[tokio::test]
    async fn a_closed_channel_is_reported_after_the_slot_is_cleared() {
        let mut rt = runtime();
        let rx = suspend_approval(&mut rt, "approval-1");
        drop(rx);
        assert_eq!(
            rt.resolve_approval("approval-1", ApprovalDecision::AllowOnce),
            Err(InteractionError::ChannelClosed)
        );
        assert!(!rt.pending_interaction.is_pending(), "槽已取走");
        assert_eq!(rt.state(), AgentRunState::Running, "运行态复位");

        let (tx, rx) = tokio::sync::oneshot::channel();
        rt.pending_interaction.claim(question(tx)).expect("槽空着");
        rt.set_state(AgentRunState::WaitingForUser);
        drop(rx);
        assert_eq!(
            rt.resolve_question(reply_with(QuestionResolution::Answered)),
            Err(InteractionError::ChannelClosed),
            "作答送不出去要让用户知道"
        );
        assert!(!rt.pending_interaction.is_pending(), "槽已取走");
    }

    /// 放弃送不出去不算错：等待端已按放弃收尾，用户的决定没丢
    #[tokio::test]
    async fn a_dismissed_answer_tolerates_a_closed_channel() {
        let mut rt = runtime();
        let (tx, rx) = tokio::sync::oneshot::channel();
        rt.pending_interaction.claim(question(tx)).expect("槽空着");
        rt.set_state(AgentRunState::WaitingForUser);
        drop(rx);

        rt.resolve_question(reply_with(QuestionResolution::Dismissed))
            .expect("放弃送不出去算成功");
        assert!(!rt.pending_interaction.is_pending(), "槽照样取走");
        assert_eq!(rt.state(), AgentRunState::Running, "运行态复位");
    }

    /// 回执只在运行态确实是等用户时复位：别的状态（已经在跑、已收尾）原样留着
    #[tokio::test]
    async fn the_run_state_only_moves_when_it_was_waiting_for_the_user() {
        let mut rt = runtime();
        let (tx, _rx) = tokio::sync::oneshot::channel();
        rt.pending_interaction
            .claim(approval("approval-1", tx))
            .expect("槽空着");
        rt.set_state(AgentRunState::Running);

        rt.resolve_approval("approval-1", ApprovalDecision::Deny)
            .expect("命中");
        assert_eq!(rt.state(), AgentRunState::Running, "Running 不被改写");
    }
}
