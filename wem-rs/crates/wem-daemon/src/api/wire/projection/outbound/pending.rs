//! 挂起交互的投影：等用户点头的审批与等用户回答的提问。
//!
//! 回执通道不在事实里，快照也不带它——协议层不该有往内核送决定的路子。

use wem_agent::agent::tools::question::Question;

use wem_protocol::wire::agent::event::{QuestionOptionView, UserQuestionView};
use wem_protocol::wire::agent::pending::{PendingApprovalSnapshot, PendingQuestionSnapshot};

use super::permission::{decision_reason_view, rule_update_view};

/// 挂起审批 → 线上快照：事实的六个字段一一对应。回执通道不在事实里，
/// 快照也不带它——协议层不该有往内核送决定的路子。
pub(crate) fn approval_view(
    request: &wem_agent::agent::runtime::ApprovalRequest,
) -> PendingApprovalSnapshot {
    let wem_agent::agent::runtime::ApprovalRequest {
        approval_id,
        tool_name,
        args,
        message,
        reason,
        suggestions,
    } = request;
    PendingApprovalSnapshot {
        approval_id: approval_id.clone(),
        tool_name: tool_name.clone(),
        args: args.clone(),
        message: message.clone(),
        reason: decision_reason_view(reason),
        suggestions: suggestions.iter().map(rule_update_view).collect(),
    }
}

/// 挂起提问 → 线上快照：每问逐档翻，自动解决窗口原样带走。
pub(crate) fn question_request_view(
    request: &wem_agent::agent::runtime::QuestionRequest,
) -> PendingQuestionSnapshot {
    let wem_agent::agent::runtime::QuestionRequest {
        questions,
        auto_resolution_ms,
    } = request;
    PendingQuestionSnapshot {
        questions: questions.iter().map(user_question_view).collect(),
        auto_resolution_ms: *auto_resolution_ms,
    }
}

/// 内核提问 → 线上提问：七个字段一一对应。事件流与挂起快照共用这一份。
pub(crate) fn user_question_view(question: &Question) -> UserQuestionView {
    let Question {
        id,
        header,
        question,
        detail,
        options,
        multi_select,
    } = question;
    UserQuestionView {
        id: id.clone(),
        header: header.clone(),
        question: question.clone(),
        detail: detail.clone(),
        options: options
            .iter()
            .map(|option| QuestionOptionView {
                label: option.label.clone(),
                description: option.description.clone(),
            })
            .collect(),
        multi_select: *multi_select,
    }
}
