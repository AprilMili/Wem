//! 内核报告「正在发生什么」的更新。
//!
//! 字段一律用内核自己的类型：消息记录里的消息种类、provider 上报的用量、内核的
//! 提问词汇、循环阶段。出线的形状是 wem-protocol 的 AgentEvent，由 daemon 逐档
//! 投影——两边各一份，内核加一种更新时投影先编译不过。
//!
//! 一次对话的更新流（按发生顺序）：
//! PhaseChanged(准备) → ThinkingDelta* → TextDelta*
//!   → ToolCallBegin → [PermissionRequired]? → ToolCallEnd → PhaseChanged(准备) …
//!   → UsageReported → RunSettled；每步组装后先有一条 ContextChanged（上下文变了）
//!
//! 问模型失败要重试时，退避等待之前先来一条 Retry，随后才是新一次尝试的增量。
//! 取消请求一到先来 PhaseChanged(Cancelling)，再到这一轮的结局。
//!
//! 占用数字不随事件推：循环只发「上下文变了」的信号（ContextChanged），报告经
//! ContextManager::report 查询；服务商回报的真实用量是另一件事，每步一条事实
//!（UsageReported）

use crate::agent::inbox::{DeliveryTiming, InputOrigin};
use crate::agent::permission::{DecisionReason, RuleUpdate};
use crate::model::vocabulary::Usage;

use crate::agent::runtime::RunOutcome;
use crate::agent::tools::question::Question;
use crate::model::vocabulary::ToolArtifactRef;

use super::LoopPhase;

#[derive(Debug, Clone)]
pub enum AgentUpdate {
    /// 模型输出的文本增量（流式逐段到达）
    TextDelta {
        text: String,
    },
    ThinkingDelta {
        text: String,
    },
    /// 输入入队（忙时投递）：id 是排队条目的凭据，客户端据此维护排队列表
    InputQueued {
        id: String,
        text: String,
        /// 来源事实（业务翻好）：决定排队区的显示与「能不能撤回」
        origin: InputOrigin,
        /// 投递档位：说清「下一步生效」还是「本轮结束后」
        delivery: DeliveryTiming,
    },
    /// 输入出队（被消费或用户取回）：id 与 InputQueued 配对。
    /// text 带上被消费的正文：事件自足，客户端的显示不依赖排队区里还剩这一条
    ///（条目可能因撤回/顺序不同而不在），排队区只留「撤回编辑」一个用途
    InputClaimed {
        id: String,
        text: String,
        origin: InputOrigin,
    },
    ToolCallBegin {
        id: String,
        name: String,
        args: serde_json::Value,
    },
    /// 工具执行中给人的进度（「编译 50%」）：不进上下文，挂到 call_id 那张卡片上
    ToolProgress {
        call_id: String,
        text: String,
    },
    /// 一个工具执行完成：result_summary 是截断后的结果内容，summary 是工具
    /// 自己给的界面摘要
    ToolCallEnd {
        id: String,
        result_summary: String,
        summary: String,
        is_error: bool,
    },
    /// 工具被权限引擎判为需要用户审批，循环挂起等待决定。
    /// approval_id 全局唯一，审批回执必须原样带回它
    PermissionRequired {
        approval_id: String,
        tool_name: String,
        args: serde_json::Value,
        message: String,
        reason: DecisionReason,
        suggestions: Vec<RuleUpdate>,
    },
    /// 循环进度：当前第几圈。圈数不设上限（上限只来自 token 预算）
    StepProgress {
        step: u32,
    },
    PhaseChanged {
        phase: LoopPhase,
    },
    /// 模型调用失败，循环正按退避重试。等待期间界面唯一能说的事实都在这里：
    /// attempt 是第几次重试（从 1 起），max_attempts 是重试上限，delay_ms 是这次
    /// 实际要等的时长（已含 Retry-After 与抖动），reason 是错误的一句话摘要
    Retry {
        attempt: u32,
        max_attempts: u32,
        delay_ms: u64,
        reason: String,
    },
    /// 服务商对刚完成那次模型调用上报的用量：每步至多一条事实，统计、校准、
    /// tok/s 与成本都从它取。上下文占用不在里面——那是报告的事（见 ContextChanged）
    UsageReported {
        /// 这一轮实际用的模型名
        model: String,
        /// 这一路端点的名号（None = 它不报名号）
        endpoint: Option<String>,
        report: Usage,
    },
    /// 上下文变了（每步组装后；换模型、手动压缩、清空、回退之后也发）。只带代数，
    /// 不带数字：占用经 ContextManager::report 查询，订阅方按代数丢弃迟到的旧报告
    ContextChanged {
        generation: u64,
    },
    /// 系统提示：不进任何队列的纯广播（容灾切换、压缩停滞、回退回执）
    SystemNotice {
        text: String,
    },
    /// 结构化提问（ask_user）：客户端呈现选项，回执经 session.resolve_question
    /// 送回。auto_resolution_ms = 非阻塞问题的自动解决窗口
    UserQuestionRequired {
        questions: Vec<Question>,
        auto_resolution_ms: Option<u64>,
    },
    /// 单个 loop 结束（一次模型调用 + 一批工具执行完成；后面可能还有自动续跑）
    LoopEnd,
    /// 整个运行尘埃落定：一次 Run 恰好发一次，成功、取消、失败走同一个信号，
    /// 终态只在 outcome 里区分
    RunSettled {
        outcome: RunOutcome,
    },
    /// 出了什么事（原因）。收口信号随后由 RunSettled 发，两者职责不重叠
    Error {
        message: String,
    },
}

/// 工具结束事件里的 result_summary：截断的结果内容（16KB 上限盖得住 apply_patch 的
/// 完整 diff；更长的全文在落盘产物里，恢复会话时界面另从持久化消息取）。
/// 错误结果带 Error 前缀，有落盘产物就附上引用。
///
/// 只认消息记录里也有的三样（正文、是否标红、产物引用）：实时发事件与断线补发
/// 从消息记录重建事件，走的必须是同一个式子，补回来的才和当时发出去的一样
pub(crate) fn tool_call_end_summary(
    content: &str,
    is_error: bool,
    artifact: Option<&ToolArtifactRef>,
) -> String {
    let cap = content.floor_char_boundary(content.len().min(16_000));
    let mut summary = if is_error {
        format!("Error: {}", &content[..cap])
    } else {
        content[..cap].to_string()
    };
    if let Some(artifact) = artifact {
        summary.push('\n');
        summary.push_str(&artifact.model_reference());
    }
    summary
}
