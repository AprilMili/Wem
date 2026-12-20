//! 判定 —— 参数解析与语义校验、权限判决、PreToolUse 钩子，以及判定结果三态。

use crate::agent::events::AgentUpdate;
use crate::agent::permission::{Decision, DecisionReason, ToolFacts};
use crate::agent::runtime::tool_batch::PendingToolCall;
use crate::agent::tools::{AgentToolSet, EventSink, ToolEntry};

use super::ToolGate;
use super::{ClearedCall, ToolFootprint, merge_notes, usage_hint_for};

/// 一次调用判定的去向。能不能跑只在这里出结论，执行阶段照着它走
pub(super) enum Scheduled<'a> {
    /// 过了权限门：可以执行（默认与同批的其他调用并行，见 run_parallel）
    Cleared { cleared: ClearedCall<'a> },
    /// 要先问用户（审批通过后才换成 ClearedCall）
    Ask {
        call: CandidateCall<'a>,
        /// 要问的三件事：说明、原因、建议（构造点已有，不必再带整个 Decision）
        ask: AskPrompt,
    },
    /// 不执行，带一句回灌模型的话
    Refused {
        call: &'a PendingToolCall,
        refusal: Refusal,
        footprint: ToolFootprint,
    },
}

/// 不执行的三种来由：各自的措辞与计数档位不同
pub(super) enum Refusal {
    /// 权限规则 / 工具 Forbid / PreToolUse 钩子拦下。理由由判定点写好
    Denied(String),
    /// 本步工具集里没有这个工具（带的说明由业务出词，None = 内核只报不存在）
    Unknown(Option<String>),
    /// 参数解析或语义校验没过
    Invalid(String),
}

/// 过了判定、还没走到执行的一次调用。要用户点头的调用停在这一步，
/// 审批通过后才换成 ClearedCall
pub(super) struct CandidateCall<'a> {
    pub(super) call: &'a PendingToolCall,
    pub(super) entry: &'a ToolEntry,
    pub(super) args: serde_json::Value,
    pub(super) note: Option<String>,
    pub(super) footprint: ToolFootprint,
}

/// 一次审批要问的三件事（从 `Decision::Ask` 取出的载荷）
pub(super) struct AskPrompt {
    pub(super) message: String,
    pub(super) reason: DecisionReason,
    pub(super) suggestions: Vec<crate::agent::permission::RuleUpdate>,
}

impl<'a> CandidateCall<'a> {
    pub(super) fn name(&self) -> &str {
        &self.call.name
    }
}

impl ToolGate {
    /// 第一步，拿着权限闸门的锁：解析并校验参数，再查权限引擎
    pub(super) async fn judge_calls<'a>(
        &self,
        tool_calls: &'a [PendingToolCall],
        tool_set: &'a AgentToolSet,
        working_dir: &std::path::Path,
    ) -> (Vec<Scheduled<'a>>, Vec<(CandidateCall<'a>, Decision)>) {
        let mut scheduled = Vec::with_capacity(tool_calls.len());
        let mut candidates = Vec::with_capacity(tool_calls.len());
        let mut gate = self.components.permission.lock().await;
        for call in tool_calls {
            // 先救能救的（双编码、尾巴脏、空参）。救不回来的是半截 JSON，输出被截断，
            // 结果不可预期，判错回传让模型重发。此判定只此一处，上游不再预过滤
            let (mut args, mut note) = match crate::agent::tools::args::parse(&call.args_json) {
                Ok(parsed) => (
                    parsed.value,
                    merge_notes(
                        call.name_note.clone(),
                        parsed.repair.map(|repair| repair.to_string()),
                    ),
                ),
                Err(error) => {
                    // 留痕：参数解析失败只回给模型不够。
                    // 出了「工具卡住」这类问题，没有这条日志就查不到现场
                    // （是模型写坏了，还是参数被截断）
                    tracing::warn!(
                        tool = %call.name,
                        args_bytes = call.args_json.len(),
                        %error,
                        "工具参数解析失败"
                    );
                    self.components
                        .sink
                        .emit(AgentUpdate::ToolCallBegin {
                            id: call.id.clone(),
                            name: call.name.clone(),
                            args: serde_json::Value::Null,
                        })
                        .await;
                    let usage = usage_hint_for(tool_set, &call.name)
                        .map(|hint| format!("\n{hint}"))
                        .unwrap_or_default();
                    scheduled.push(Scheduled::Refused {
                        call,
                        refusal: Refusal::Invalid(format!(
                            "参数无效（疑似输出被截断）：{error}。请重新发起该调用\n{usage}"
                        )),
                        footprint: ToolFootprint::default(),
                    });
                    continue;
                }
            };
            // 参数形状归一（单数 path 变成 files 的第一项这类）：由工具自己声明，
            // 搬过就并进同一份提示。未知工具没有声明可跑，事件照旧先发
            let known = tool_set.get(&call.name);
            if let Some(entry) = known
                && let Some(shape) = entry.tool().normalize_input(&mut args)
            {
                note = merge_notes(note, Some(shape));
            }

            self.components
                .sink
                .emit(AgentUpdate::ToolCallBegin {
                    id: call.id.clone(),
                    name: call.name.clone(),
                    args: args.clone(),
                })
                .await;

            let Some(entry) = known else {
                let available: Vec<String> =
                    tool_set.defs().iter().map(|def| def.name.clone()).collect();
                let hint = self
                    .components
                    .surface
                    .explain_unknown(&call.name, &available);
                scheduled.push(Scheduled::Refused {
                    call,
                    refusal: Refusal::Unknown(hint),
                    footprint: ToolFootprint::default(),
                });
                continue;
            };

            // 校验排在权限之前。失败回灌模型并附用法：校验不过最常见的原因就是参数形状不对
            if let Err(message) = entry.tool().validate_input(&args) {
                scheduled.push(Scheduled::Refused {
                    call,
                    refusal: Refusal::Invalid(format!(
                        "{message}\n{}",
                        crate::agent::tools::args::usage_hint(entry.tool())
                    )),
                    footprint: ToolFootprint::default(),
                });
                continue;
            }

            // 能力面：文件类工具给路径，shell 类工具给命令，权限规则按它们匹配。
            // 同一份事实也是审计要记的东西，判定完随调用带下去
            let paths = entry.path_targets(&args, working_dir);
            let command = entry.command_target(&args);
            let decision = gate.check(&ToolFacts {
                name: &call.name,
                paths: &paths,
                command: command.as_deref(),
                provider_verdict: entry.provider_verdict().cloned(),
            });
            let footprint = ToolFootprint { paths, command };
            match decision {
                Decision::Deny { .. } => scheduled.push(Scheduled::Refused {
                    call,
                    refusal: Refusal::Denied(format!("Permission denied for tool: {}", call.name)),
                    footprint,
                }),
                decision => candidates.push((
                    CandidateCall {
                        call,
                        entry,
                        args,
                        note,
                        footprint,
                    },
                    decision,
                )),
            }
        }
        (scheduled, candidates)
    }
    /// 第二趟，锁外：跑 PreToolUse 钩子，把它的结论和权限引擎的判定合成一条。
    /// 询问只有一条通道，一次只等一个审批，所以在这里一次问清，执行时不再把关
    pub(super) async fn apply_pre_hooks<'a>(
        &self,
        candidates: Vec<(CandidateCall<'a>, Decision)>,
        scope_id: &str,
        working_dir: &std::path::Path,
        scheduled: &mut Vec<Scheduled<'a>>,
    ) {
        let hooks = self.hooks_snapshot();
        for (candidate, mut decision) in candidates {
            let CandidateCall {
                call,
                entry,
                args,
                note,
                footprint,
            } = candidate;
            // 引擎已经拒绝：钩子只能收紧，收不动一个拒绝，脚本不必再跑
            if let Decision::Deny { .. } = decision {
                scheduled.push(Scheduled::Refused {
                    call,
                    refusal: Refusal::Denied(format!("Permission denied for tool: {}", call.name)),
                    footprint,
                });
                continue;
            }
            // 脚本做实质检查（拦命令、审参数）要看得见上下文
            let payload = serde_json::json!({
                "event": "pre_tool_use",
                "session_id": scope_id,
                "cwd": working_dir.to_string_lossy(),
                "tool": &call.name,
                "tool_input": &args,
            });
            let pre = hooks
                .run(
                    crate::agent::hook::HookEvent::PreToolUse,
                    Some(&call.name),
                    &payload,
                )
                .await;
            // Pre 的 additionalContext 暂无附着点，结果还没产生。留痕，不静默
            if let Some(context) = &pre.additional_context {
                tracing::debug!(tool = %call.name, context = %context, "PreToolUse additionalContext（暂无回灌通道）");
            }
            // 钩子要问就转成一次真实询问，问的也只是「这次调用能不能跑」。引擎已经在
            // 问时保留引擎那份：它带着命中的规则，理由更完整，不叠第二问
            match pre.decision {
                crate::agent::hook::HookDecision::Block(message) => {
                    scheduled.push(Scheduled::Refused {
                        call,
                        refusal: Refusal::Denied(format!("blocked by PreToolUse hook: {message}")),
                        footprint,
                    });
                    continue;
                }
                crate::agent::hook::HookDecision::Ask(message) => {
                    if !matches!(decision, Decision::Ask { .. }) {
                        decision = hook_ask(&call.name, message);
                    }
                }
                crate::agent::hook::HookDecision::Pass => {}
            }
            // 引擎已放行：凭据就在判决里，调用当场换成可执行的形态
            if let Decision::Allow { clearance, .. } = decision {
                scheduled.push(Scheduled::Cleared {
                    cleared: ClearedCall {
                        clearance,
                        entry,
                        id: call.id.clone(),
                        args,
                        note,
                        footprint,
                    },
                });
                continue;
            }
            // 只剩 Ask：Deny 与 Allow 在上面已经出局
            if let Decision::Ask {
                message,
                reason,
                suggestions,
            } = decision
            {
                scheduled.push(Scheduled::Ask {
                    call: CandidateCall {
                        call,
                        entry,
                        args,
                        note,
                        footprint,
                    },
                    ask: AskPrompt {
                        message,
                        reason,
                        suggestions,
                    },
                });
            }
        }
    }
}

/// PreToolUse hook 的 ask 转成权限引擎的一次询问：一条审批通道、一种等待语义
///（取消 / 超时 / 无通道一律按拒绝）。决策原因用 Hook——界面与日志因此能区分
/// 「脚本在问」与「内置危险识别在问」
fn hook_ask(tool_name: &str, reason: String) -> Decision {
    Decision::Ask {
        message: format!("PreToolUse hook 要求确认后再使用 {tool_name}"),
        reason: DecisionReason::Hook { reason },
        suggestions: Vec::new(),
    }
}
