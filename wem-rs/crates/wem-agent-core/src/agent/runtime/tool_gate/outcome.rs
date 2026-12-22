//! 一次工具调用的产出与审计事实，以及没执行的调用怎么收尾。

use std::collections::HashSet;
use std::path::PathBuf;

use crate::agent::permission::DecisionReason;
use crate::agent::runtime::tool_batch::PendingToolCall;
use crate::agent::tools::{AgentToolSet, ToolResult};

use super::judge::{Refusal, Scheduled};

/// 一次工具调用的完整产出：结果 + 工具给的界面摘要（随 ToolCallEnd 事件发出）
/// + 审计事实（随结构化日志发出）
pub(crate) struct ToolCallOutcome {
    pub id: String,
    pub result: ToolResult,
    pub summary: String,
    pub(super) audit: CallAudit,
}

/// 一次调用的审计事实。字段按「事后要回答什么」定：谁（agent）调了什么
/// （tool + footprint）、放没放行（cleared）、没放行的来由（denial）、花了多久
/// （elapsed_ms）。
pub(super) struct CallAudit {
    pub(super) tool: String,
    /// 过了权限门。false = 被拒、工具不存在、参数无效、已取消、审批冲突
    pub(super) cleared: bool,
    /// 引擎判决或钩子拦下时的结构化原因。工具不存在、参数无效、取消、用户拒绝
    /// 审批没有引擎侧的原因——是 None
    pub(super) denial: Option<DecisionReason>,
    /// 执行耗时。没执行的调用没有耗时——「没有」不写成 0
    pub(super) elapsed_ms: Option<u64>,
    /// 判定阶段抽出的资源面：写工具的 paths 就是它改的文件
    pub(super) footprint: ToolFootprint,
}

/// 一次调用声明的资源面。权限判定与审计读同一份事实——门看什么，账上记什么
#[derive(Debug, Clone, Default)]
pub(super) struct ToolFootprint {
    pub(super) paths: Vec<PathBuf>,
    pub(super) command: Option<String>,
}

impl ToolCallOutcome {
    /// 没执行就收尾的调用：拒绝、工具不存在、参数无效、取消、审批冲突
    pub(super) fn refused(
        id: String,
        tool: String,
        footprint: ToolFootprint,
        result: ToolResult,
        summary: String,
    ) -> Self {
        Self {
            id,
            result,
            summary,
            audit: CallAudit {
                tool,
                cleared: false,
                denial: None,
                elapsed_ms: None,
                footprint,
            },
        }
    }
}

/// 一句话截断（审计摘要用）：按字符，超出加省略号
fn brief(text: &str, limit: usize) -> String {
    let mut out: String = text.chars().take(limit).collect();
    if text.chars().count() > limit {
        out.push('…');
    }
    out
}

/// 几处纠正说明合成一句，用分号隔开（名字纠正与参数修复各一声）
pub(super) fn merge_notes(first: Option<String>, second: Option<String>) -> Option<String> {
    match (first, second) {
        (Some(first), Some(second)) => Some(format!("{first}；{second}")),
        (Some(first), None) => Some(first),
        (None, second) => second,
    }
}

/// 这个工具的用法说明；名字不在工具集里就是 None（调用方按「没有说明」处理，
/// 不再拼出一个空段）
pub(super) fn usage_hint_for(tool_set: &AgentToolSet, name: &str) -> Option<String> {
    tool_set
        .get(name)
        .map(|entry| crate::agent::tools::tool_args::usage_hint(entry.tool()))
}

/// 被拒绝、工具不存在、参数无效的调用各回一条结果。名字写错时只说「不存在」——
/// 纠正与建议是业务的事（wem-agent 的 tools::suggestion），内核不猜
pub(super) fn refusal_outcomes(scheduled: &[Scheduled<'_>]) -> Vec<ToolCallOutcome> {
    scheduled
        .iter()
        .filter_map(|item| {
            let Scheduled::Refused {
                call,
                refusal,
                footprint,
            } = item
            else {
                return None;
            };
            let (result, summary, denial) = match refusal {
                Refusal::Denied { message, reason } => (
                    ToolResult::denied(message.clone()),
                    brief(message, 80),
                    Some(reason.clone()),
                ),
                Refusal::Unknown(hint) => {
                    let reason = hint
                        .clone()
                        .unwrap_or_else(|| format!("没有名为 '{}' 的工具", call.name));
                    (ToolResult::denied(reason.clone()), brief(&reason, 80), None)
                }
                Refusal::Invalid(reason) => {
                    (ToolResult::error(reason.clone()), brief(reason, 80), None)
                }
            };
            let mut outcome = ToolCallOutcome::refused(
                call.id.clone(),
                call.name.clone(),
                footprint.clone(),
                result,
                summary,
            );
            outcome.audit.denial = denial;
            Some(outcome)
        })
        .collect()
}

/// 取消导致没执行的调用：一条「已取消」结果。每个调用必须有配对的结果，这是
/// 协议的不变量，模型下一轮也据此知道哪些没跑。走拒绝这一档，不计入连续失败：
/// 这不是工具出错。文案由业务给（LoopPrompt），与强制中止那条补配对的路径同一份
pub(super) fn cancelled_outcome(
    id: String,
    name: &str,
    footprint: ToolFootprint,
    cancelled_text: &str,
) -> ToolCallOutcome {
    ToolCallOutcome::refused(
        id,
        name.to_string(),
        footprint,
        ToolResult::denied(cancelled_text.to_string()),
        format!("工具 {name} 已取消"),
    )
}

/// 一批调用里没拿到结果的那些，各补一条「已取消」（见 cancelled_outcome）
pub(super) fn fill_cancelled(
    tool_calls: &[PendingToolCall],
    results: &mut Vec<ToolCallOutcome>,
    cancelled_text: &str,
) {
    let done: HashSet<String> = results.iter().map(|outcome| outcome.id.clone()).collect();
    results.extend(
        tool_calls
            .iter()
            .filter(|call| !done.contains(&call.id))
            .map(|call| {
                cancelled_outcome(
                    call.id.clone(),
                    &call.name,
                    ToolFootprint::default(),
                    cancelled_text,
                )
            }),
    );
}
