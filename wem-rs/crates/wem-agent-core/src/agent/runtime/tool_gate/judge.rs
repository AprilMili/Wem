//! 判定 —— 参数解析与语义校验、权限判决、PreToolUse 钩子，以及判定结果三态。

use crate::agent::events::AgentUpdate;
use crate::agent::permission::{Decision, DecisionReason, ToolFacts};
use crate::agent::runtime::prompt_text::PromptText;
use crate::agent::runtime::tool_batch::PendingToolCall;
use crate::agent::tools::{AgentToolSet, ToolEntry};

use super::cleared_call::ClearedCall;
use super::gate::ToolGate;
use super::outcome::{ToolFootprint, merge_notes, usage_hint_for};

/// 参数用不了的拒绝：说清楚哪里不对，再附这个工具的正确用法——校验不过最
/// 常见的原因就是参数形状不对，模型下一轮自己改对
fn invalid<'a>(call: &'a PendingToolCall, tool_set: &AgentToolSet, what: String) -> Scheduled<'a> {
    let usage = usage_hint_for(tool_set, &call.name)
        .map(|hint| format!("\n{hint}"))
        .unwrap_or_default();
    Scheduled::Refused {
        call,
        refusal: Refusal::Invalid(format!("{what}\n{usage}")),
        footprint: ToolFootprint::default(),
    }
}

/// 判定阶段的「调用开始了」事件：客户端先挂出卡片，结果随 ToolCallEnd 补齐
fn tool_call_begin(call: &PendingToolCall, args: serde_json::Value) -> AgentUpdate {
    AgentUpdate::ToolCallBegin {
        id: call.id.clone(),
        name: call.name.clone(),
        args,
    }
}

/// 一次调用判定的去向。能不能跑只在这里出结论，执行阶段照着它走
pub(super) enum Scheduled<'a> {
    /// 过了权限门：可以执行（默认与同批的其他调用并行，见 run_calls）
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

impl Scheduled<'_> {
    /// 这条调用声明要碰的路径面，不执行的没有。同一批里相交的那些按声明顺序
    /// 串行（见 run_calls）——要不要审批不影响它在链上的位置
    pub(super) fn footprint(&self) -> Option<&ToolFootprint> {
        match self {
            Self::Cleared { cleared } => Some(&cleared.footprint),
            Self::Ask { call, .. } => Some(&call.footprint),
            Self::Refused { .. } => None,
        }
    }
}

/// 不执行的三种来由：各自的措辞与计数档位不同
pub(super) enum Refusal {
    /// 权限规则 / 工具 Forbid / PreToolUse 钩子拦下。message 是判定点写好的
    /// 理由，原样回给模型——它据「配置加载失败」「被 deny 规则拒绝」决定停手，
    /// 而不是换个写法盲试；reason 是同一件事的结构化形状，进审计
    Denied {
        message: String,
        reason: DecisionReason,
    },
    /// 本步工具集里没有这个工具（说明由业务的文案出口出词，内核不认识具体工具名）
    Unknown(String),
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
    /// 第一步：解析并校验参数、抽能力事实，再让权限引擎判。
    ///
    /// 引擎的锁只圈住第二趟（纯判决，中间没有 await）：第一趟要广播事件，而
    /// emit 是 async、实现可能真 await——把 emit 关在临界区里，同会话别的 agent
    /// 的审批（apply_approval 也要这把锁）就得等一次事件回调。整批仍在一把锁里
    /// 判完：同批各条看到同一份规则，不会一条按旧规则要问、另一条按刚落下的
    /// session allow 直接放行
    pub(super) async fn judge_calls<'a>(
        &self,
        tool_calls: &'a [PendingToolCall],
        tool_set: &'a AgentToolSet,
        working_dir: &std::path::Path,
    ) -> (Vec<Scheduled<'a>>, Vec<(CandidateCall<'a>, Decision)>) {
        let mut scheduled = Vec::with_capacity(tool_calls.len());
        // 第一趟（不持锁）：解析、归一、校验、抽事实——都不需要权限引擎
        let mut prepared = Vec::with_capacity(tool_calls.len());
        for call in tool_calls {
            // 先救能救的（双编码、尾巴脏、空参）。救不回来的是半截 JSON，输出被截断，
            // 结果不可预期，判错回传让模型重发
            let (mut args, mut note) = match crate::agent::tools::tool_args::parse(&call.args_json)
            {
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
                        .send(tool_call_begin(call, serde_json::Value::Null));
                    scheduled.push(invalid(
                        call,
                        tool_set,
                        format!("参数无效（疑似输出被截断）：{error}。请重新发起该调用"),
                    ));
                    continue;
                }
            };
            // 顶层不是对象就到此为止：解析器只负责把字符串读成值，「工具的参数是
            // JSON 对象」是交给任何工具之前的契约，执行门自己守住它——上游怎么调
            // 都到不了工具本体
            if !args.is_object() {
                self.components.sink.send(tool_call_begin(call, args));
                scheduled.push(invalid(
                    call,
                    tool_set,
                    "参数不是 JSON 对象。请重新发起该调用".to_string(),
                ));
                continue;
            }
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
                .send(tool_call_begin(call, args.clone()));

            let Some(entry) = known else {
                let available: Vec<String> =
                    tool_set.defs().iter().map(|def| def.name.clone()).collect();
                scheduled.push(Scheduled::Refused {
                    call,
                    refusal: Refusal::Unknown(self.components.prompt.text(
                        PromptText::UnknownTool {
                            name: &call.name,
                            available: &available,
                        },
                    )),
                    footprint: ToolFootprint::default(),
                });
                continue;
            };

            // 校验排在权限之前。失败回灌模型并附用法：校验不过最常见的原因就是参数形状不对
            if let Err(message) = entry.tool().validate_input(&args) {
                scheduled.push(invalid(call, tool_set, message));
                continue;
            }

            // 能力面：文件类工具给路径，shell 类工具给命令，权限规则按它们匹配。
            // 同一份事实也是审计要记的东西，判定完随调用带下去
            let paths = entry.path_targets(&args, working_dir);
            let command = entry.command_target(&args);
            prepared.push(CandidateCall {
                call,
                entry,
                args,
                note,
                footprint: ToolFootprint { paths, command },
            });
        }
        // 第二趟（只在判决时持锁）：整批一次判完，判决之外的活一样都不做
        let mut candidates = Vec::with_capacity(prepared.len());
        let gate = self.components.permission.lock().await;
        for candidate in prepared {
            let decision = gate.check(&ToolFacts {
                name: &candidate.call.name,
                paths: &candidate.footprint.paths,
                command: candidate.footprint.command.as_deref(),
                provider_verdict: candidate.entry.provider_verdict.clone(),
            });
            match decision {
                Decision::Deny { message, reason } => scheduled.push(Scheduled::Refused {
                    call: candidate.call,
                    refusal: Refusal::Denied { message, reason },
                    footprint: candidate.footprint,
                }),
                decision => candidates.push((candidate, decision)),
            }
        }
        (scheduled, candidates)
    }
    /// 锁外（judge_calls 之后）：跑 PreToolUse 钩子，把它的结论与引擎的判定合成
    /// 一条。钩子只能收紧：Block 直接拒绝，Ask 只在引擎没在问时补上（引擎那份
    /// 带着命中的规则，理由更完整，不叠第二问）。放行的在这里换成可执行的形态，
    /// 要问的带上提问载荷——执行阶段不再把关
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
                        refusal: Refusal::Denied {
                            message: format!("blocked by PreToolUse hook: {message}"),
                            reason: DecisionReason::Hook { reason: message },
                        },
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
            match decision {
                // 引擎已放行：凭据就在判决里，调用当场换成可执行的形态
                Decision::Allow { clearance, .. } => scheduled.push(Scheduled::Cleared {
                    cleared: ClearedCall {
                        clearance,
                        entry,
                        id: call.id.clone(),
                        args,
                        note,
                        footprint,
                    },
                }),
                Decision::Ask {
                    message,
                    reason,
                    suggestions,
                } => scheduled.push(Scheduled::Ask {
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
                }),
                // 引擎的拒绝在判定那一趟就出了结果（judge_calls），不进钩子这一趟；
                // 留着这一臂是为了让上层加决策档位时这里编译不过，而不是悄悄少一条结果
                Decision::Deny { .. } => {
                    unreachable!("denied calls are refused during judging, before the hook pass")
                }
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
