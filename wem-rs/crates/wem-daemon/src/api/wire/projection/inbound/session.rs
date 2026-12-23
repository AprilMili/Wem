//! 会话的入线投影：创建会话的登记行（会话级设置 + 出生事实）、思考档位、投递档位、审批与提问回执、
//! 用户上下文。

use wem_agent_core::model::ThinkingLevel;

use wem_agent::agent::config::AgentRecord;
use wem_agent::agent::inbox::DeliveryTiming;
use wem_agent::agent::permission::{ApprovalDecision, RuleValue};
use wem_protocol::settings::ThinkingLevelConfig;
use wem_protocol::wire::agent::permission;
use wem_protocol::wire::agent::run::DeliveryMode;
use wem_protocol::wire::agent::session::CreateSessionRequest;

// ─── 会话创建 ──────────────────────────────────────────────────

/// sessions.create 的请求 → 主 agent 的登记行。会话级设置与出生事实各归各家：
/// model / temperature / thinking / enabled_sources / global 进设置，system_prompt /
/// folder / allowed_tools 进出生事实。可选字段覆盖缺省，空串按「没设」处理
///（system_prompt 空串等于恢复默认）
pub(crate) fn agent_record(request: CreateSessionRequest) -> AgentRecord {
    let CreateSessionRequest {
        model,
        temperature,
        system_prompt,
        folder,
        allowed_tools,
        global,
        thinking,
        enabled_sources,
    } = request;
    let mut record = AgentRecord::default();
    if let Some(model) = model {
        record.settings.model = model;
    }
    if let Some(temperature) = temperature {
        record.settings.temperature = Some(temperature);
    }
    if let Some(prompt) = system_prompt {
        record.birth.system_prompt_override = if prompt.is_empty() {
            None
        } else {
            Some(prompt)
        };
    }
    if let Some(folder) = folder {
        record.birth.working_dir = std::path::PathBuf::from(folder);
    }
    if let Some(tools) = allowed_tools {
        // 空列表等于没点名（全部工具）：「没有」不写成空
        record.birth.allowed_tools = (!tools.is_empty()).then_some(tools);
    }
    if global.unwrap_or(false) {
        record.settings.is_global = true;
    }
    record.settings.thinking = thinking.map(thinking_level);
    if let Some(sources) = enabled_sources {
        record.settings.enabled_sources = sources;
    }
    record
}

/// 思考档位四档一一对应（线上 → 内核）。非法值到不了这里：serde 在解参数时就拒了
pub(crate) fn thinking_level(level: ThinkingLevelConfig) -> ThinkingLevel {
    match level {
        ThinkingLevelConfig::Off => ThinkingLevel::Off,
        ThinkingLevelConfig::Low => ThinkingLevel::Low,
        ThinkingLevelConfig::Medium => ThinkingLevel::Medium,
        ThinkingLevelConfig::High => ThinkingLevel::High,
    }
}

// ─── 投递、审批与提问回执 ──────────────────────────────────────

/// 忙时投递档位：两档一一对应。None = 协议缺省（follow_up）
pub(crate) fn delivery_timing(mode: Option<DeliveryMode>) -> Option<DeliveryTiming> {
    mode.map(|mode| match mode {
        DeliveryMode::Steer => DeliveryTiming::NextStep,
        DeliveryMode::FollowUp => DeliveryTiming::NextTurn,
    })
}

/// 权限弹窗的选择（四态）→ 内核的判决回执
pub(crate) fn approval_decision(decision: permission::ApprovalDecisionView) -> ApprovalDecision {
    match decision {
        permission::ApprovalDecisionView::AllowOnce => ApprovalDecision::AllowOnce,
        permission::ApprovalDecisionView::AllowAlways { rule } => ApprovalDecision::AllowAlways {
            rule: rule_value(rule),
        },
        permission::ApprovalDecisionView::Deny => ApprovalDecision::Deny,
        permission::ApprovalDecisionView::DenyAlways { rule } => ApprovalDecision::DenyAlways {
            rule: rule_value(rule),
        },
    }
}

/// 规则值 → 内核的规则值
fn rule_value(value: permission::RuleValueView) -> RuleValue {
    let permission::RuleValueView {
        tool_name,
        rule_content,
    } = value;
    RuleValue {
        tool_name,
        rule_content,
    }
}

/// 提问回执：答案与结束原因逐档翻（内核那一份是 ask_user 的词汇）。线上叫法不进内核——
/// 边界的参数翻译只在这一处发生
pub(crate) fn question_reply(
    reply: &wem_protocol::wire::agent::event::QuestionReplyView,
) -> wem_agent::agent::tools::question::QuestionReply {
    use wem_agent::agent::tools::question::QuestionResolution;
    use wem_protocol::wire::agent::event::QuestionResolutionView as WireResolution;

    wem_agent::agent::tools::question::QuestionReply {
        answers: reply
            .answers
            .iter()
            .map(|answer| wem_agent::agent::tools::question::QuestionAnswer {
                id: answer.id.clone(),
                selected: answer.selected.clone(),
                custom: answer.custom.clone(),
            })
            .collect(),
        resolution: match reply.resolution {
            WireResolution::Answered => QuestionResolution::Answered,
            WireResolution::Auto => QuestionResolution::Auto,
            WireResolution::Dismissed => QuestionResolution::Dismissed,
        },
    }
}

// ─── 用户上下文 ────────────────────────────────────────────────

/// 客户端上报的用户当前状态 → 内核的环境层输入
pub(crate) fn user_context(
    context: wem_protocol::wire::agent::context::UserContextView,
) -> wem_agent_core::agent::runtime::UserContext {
    let wem_protocol::wire::agent::context::UserContextView { ide_context } = context;
    wem_agent_core::agent::runtime::UserContext { ide_context }
}
