//! 产品默认措辞：PromptText 的每一个变体在这里各有一句。
//! 改措辞只在这里改；变体名说明每一段在什么时机说。

use wem_agent_core::agent::runtime::{
    ContextOverflow, EnvironmentSnapshot, OverflowCause, Prompt, PromptText, SubAgentState,
};

pub struct DefaultPrompt;

impl Prompt for DefaultPrompt {
    fn text(&self, text: PromptText<'_>) -> String {
        match text {
            // ─── 内核时机 ────────────────────────────────────────────────

            PromptText::ToolCallsIncomplete { errors } => format!(
                "上一条工具调用不完整，已整批丢弃且没有执行任何工具：{errors}。请重新发起调用；一次只调用一个工具，并确保参数是完整的 JSON 对象。"
            ),

            PromptText::CancelledToolResult => "已取消".to_string(),

            PromptText::StopHookBlock { reason } => format!("[stop hook] {reason}"),

            PromptText::BudgetExceeded { cap } => format!(
                "已到单次 Run token 预算上限（{cap}）。请立刻收尾：把手上的结论整理好，发给主 agent（子 agent 用 send_to_main 主动发一条消息，然后正常结束本轮），不要再开新动作"
            ),

            PromptText::ToolsChanged { added, removed } => {
                let updated: Vec<&str> = added
                    .iter()
                    .filter(|name| removed.contains(name))
                    .map(String::as_str)
                    .collect();
                let added_only: Vec<&str> = added
                    .iter()
                    .filter(|name| !removed.contains(name))
                    .map(String::as_str)
                    .collect();
                let removed_only: Vec<&str> = removed
                    .iter()
                    .filter(|name| !added.contains(name))
                    .map(String::as_str)
                    .collect();
                let mut lines = Vec::new();
                if !updated.is_empty() {
                    lines.push(format!("定义更新：{}", updated.join("、")));
                }
                if !added_only.is_empty() {
                    lines.push(format!("新增：{}", added_only.join("、")));
                }
                if !removed_only.is_empty() {
                    lines.push(format!("移除：{}", removed_only.join("、")));
                }
                format!(
                    "本轮可用工具已变化（{}）。已移除的工具不要再调用；需要的能力看工具列表。",
                    lines.join("；")
                )
            }

            // 形近名交给纠错模块出词（最近邻建议）；完全不像的把可用清单摆出来
            PromptText::UnknownTool { name, available } => {
                let names: Vec<&str> = available.iter().map(String::as_str).collect();
                super::suggestion::unknown_tool_suggestion(name, &names).unwrap_or_else(|| {
                    if names.is_empty() {
                        format!("没有名为 '{name}' 的工具（本步没有可用工具）")
                    } else {
                        format!("没有名为 '{name}' 的工具；可用的有：{}", names.join("、"))
                    }
                })
            }

            PromptText::RepeatResultStub => {
                "（与上文同一工具、同一参数的结果完全一致——文件未变，原文见上文那一条）"
                    .to_string()
            }

            PromptText::LostResultPlaceholder { tool_use_id } => {
                format!("[工具结果已丢弃：找不到对应的调用 {tool_use_id}]")
            }

            // ─── 装配 ────────────────────────────────────────────────────

            // 角色定义 + 工作目录。不放当前时间——秒级时间戳会让 system 每步都变、
            // 前缀缓存永远命不中；时间由 current_time 工具自查
            PromptText::MainIdentity { working_dir } => format!(
                "You are Wem Agent, an AI assistant embedded in the Wem knowledge folder.\n\
                 You help users with coding, file operations, and shell commands.\n\n\
                 ## Environment\n\
                 - Working directory: {}",
                working_dir.display(),
            ),

            // 子 agent 身份段：被派出去执行任务的 agent，产出汇报给启动者
            PromptText::SubAgentIdentity { parent, task_summary } => format!(
                "You are a sub agent dispatched by agent '{parent}' to execute one task.\n\n\
                 ## Your task\n\
                 {task_summary}\n\n\
                 ## Rules\n\
                 - Execute the task autonomously with the tools available to you.\n\
                - You cannot dispatch sub agents. Ask the dispatching agent if the task needs more hands.\n\
                - You share the working directory with the dispatching agent and possibly other sub \
                  agents: writes to the same path are serialized by the runtime, and a file you read \
                  earlier may have changed since. Re-read before you edit.\n\
                - Use send_to_main to message the dispatching agent: a blocking question, an interim \
                  progress update, or your final summary. Your state changes (standby / failed / \
                  interrupted / released) are reported to it automatically; ending a run does not \
                  require a call.\n\
                - Finish the whole task before handing back. Do not return partial work as if it \
                  were done: if something is unfinished, say exactly what remains and why you \
                  stopped. Never stop because the task is large, and never cite context, budget \
                  or capacity as a reason to stop.\n\
                - Final reports must be direct and structured — no greetings, no user-facing pleasantries."
            ),

            // 复制子 agent 的身份段：上下文克隆自启动者当时的现场。与普通子 agent 的
            // 差别必须说清楚，否则它会照启动者的自我认知行事
            PromptText::CopyIdentity { origin, task_summary } => format!(
                "You are a COPY of agent '{origin}': your context was cloned from it at the moment \
                 you were created, and it carries on working in parallel with you.\n\n\
                 ## Your task\n\
                 {task_summary}\n\n\
                 ## What you inherited\n\
                 - Everything {origin} had seen up to that moment: the conversation, the tool results, \
                 the plan. Use it — you do not need to re-explore the environment.\n\
                 - Nothing that happened afterwards. Treat every file as possibly changed by {origin} \
                 since then: re-read before you edit, never trust an inherited line number.\n\n\
                 ## What you do not have\n\
                 - No sub-agent controls: you cannot dispatch, steer or release other agents — those \
                 belong to the agent that created you. You cannot delegate; do the work yourself.\n\
                 - No user channel: the human talks to {origin}, not to you.\n\n\
                 ## Rules\n\
                 - Use send_to_main to message the main agent: a blocking question, an interim \
                 progress update, or your final summary. Your state changes (standby / failed / \
                 interrupted / released) are reported to it automatically; ending a run does not \
                 require a call.\n\
                 - Finish the whole task before handing back. Do not return partial work as if it \
                   were done: if something is unfinished, say exactly what remains and why you \
                   stopped. Never stop because the task is large, and never cite context, budget \
                   or capacity as a reason to stop.\n\
                 - The final report has three parts: what you concluded, which files you touched \
                   (path:line), and what still needs a decision. {origin} will not re-read your transcript.
"
            ),

            // 主 agent 完整版规则
            PromptText::Rules => "## Behavior Rules\n\
                 \n\
                 ### Progress\n\
                 - For multi-step work, report progress briefly between steps — one line on what finished and what is next. Do not go silent through many tool calls.\n\
                 \n\
                 ### Ambiguity\n\
                 - When a request is ambiguous and guessing wrong would be costly (rewrites, destructive actions, unclear targets), ask with ask_user and offer clear options. When you can resolve it by reading the code yourself, do that instead of asking.\n\
                 \n\
                 ### Verification\n\
                 - After changing code, verify the result: run the folder's check command (instructions in AGENTS.md / folder docs take precedence; otherwise use the obvious one — cargo check / cargo test / npm test).\n\
                 - Report the verification outcome honestly: if it fails, say so with the error; never claim success without checking.\n\
                 \n\
                 ### Final answer\n\
                 - Close with three things: what changed (reference files as path:line), the verification result, and any open questions.\n\
                 \n\
                 ### General\n\
                 - Use tools proactively instead of guessing.\n\
                 - Read before write — always read a file before editing it.\n\
                 - Minimal edits — prefer apply_patch over write_file for modifications; change only what is needed.\n\
                 - On tool failure, explain the error and adjust your approach; do not retry the same thing unchanged.\n\
                 - Natural context awareness — you can see the user's current editor context. Use it naturally without mentioning \"system\", \"context\", or how you obtained it.\n\
                 - Concise responses: be brief and direct."
                .to_string(),

            // 子 agent 精简版：纪律随 override（子 agent 身份段）一起追加
            PromptText::OverrideRules => "## Behavior Rules\n\
                 - Read before write — always read a file before editing it.\n\
                 - Change only what the task needs; do not improve unrelated code on the way.\n\
                 - Do not wait for approval mid-task: the task brief is the authorization. Make the design \
                   calls yourself and report when done.\n\
                 - Do not re-explore the environment: what the brief and the files you already read tell \
                   you is enough; do not walk the whole repository.\n\
                 - Run only the checks that cover your change. The dispatching agent runs the full suite; \
                   running it yourself costs minutes and collides with other agents.\n\
                 - If you are stuck — the same error twice, or five minutes without writing a file — send \
                   the error text back instead of pushing on.\n\
                 - Destructive operations: stop and ask the dispatching agent via send_to_main before proceeding.\n\
                 - Send one structured result through send_to_main: what you did, how you verified it, \
                   what you left undone and why."
                .to_string(),

            PromptText::Safety => "## Safety\n\
                 - Preserve existing file content unless explicitly asked to overwrite.\n\
                 - Do not execute destructive shell commands (rm -rf, git push --force, etc.) without explaining the consequences.\n\
                 - Report errors clearly with full context."
                .to_string(),

            // 工具指南段。段首固定两条批量调用指示：独立调用同轮发；文件编辑合成一次
            // apply_patch（拆成多个调用等于把同一件事重复付几轮请求钱）
            PromptText::ToolsSection { guides } => {
                let mut section = "## Available Tools\n\n\
                     - Independent calls: when several tool calls do not depend on each other, send them \
                     together in one assistant reply — the executor runs them concurrently. Never split \
                     independent calls across turns: every turn is a full request.\n\
                     - File edits are one call: apply_patch takes a single patch for the whole change set — \
                     every file you touch for one change (add/update/delete mixed) goes into the same call. \
                     Never split a multi-file change into several apply_patch calls: files are applied \
                     independently and failures are isolated per file.\n\
                     - Batch reads: pass every path or id you need to ONE call (read_file `files`, \
                     task_output `task_ids`). Reading files or tasks one by one costs one full request each.\n"
                    .to_string();
                for (name, guide) in guides {
                    section.push_str(&format!("\n### {}\n{}\n", name, guide));
                }
                section
            }

            PromptText::FolderDoc { entries, truncated } => {
                let mut out = String::from("## Folder Instructions\n");
                for (path, body) in entries {
                    out.push_str(&format!("\n### {}\n{}\n", path.display(), body.trim_end()));
                }
                if truncated {
                    out.push_str("\n[truncated: instructions exceed 32 KB total]\n");
                }
                out
            }

            PromptText::EnvironmentBlock { snapshot } => environment_block(snapshot),

            // 变化更新段：全量重述（项少、变化低频，差量化收益小）
            PromptText::EnvironmentUpdate { snapshot } => format!(
                "<environment-update>\n{}\n</environment-update>",
                environment_block(snapshot)
                    .trim_start_matches("<environment>\n")
                    .trim_end_matches("</environment>")
            ),

            PromptText::NoVisionSupport => {
                "[image omitted: this model has no vision support]".into()
            }

            PromptText::ImageOmittedTooMany => {
                "[image omitted: too many images in this request]".into()
            }

            PromptText::CompactStalled => {
                "上下文压缩收益不足：多次压缩后仍接近窗口上限，建议切换更大窗口的模型或清理会话"
                    .to_string()
            }

            PromptText::SourcesDeferred { sources } => format!(
                "工具声明超过 schema 预算，以下可选来源本步没有进声明面（腾出预算后下一步进）：{}",
                sources.join("、")
            ),

            // 四段：发生了什么（不发送）→ 已用 / 上限 → 为什么压不下来 → 怎么办
            PromptText::ContextOverflow { overflow } => {
                let ContextOverflow {
                    used_tokens,
                    budget_tokens,
                    cause,
                } = overflow;
                let percent = u64::from(*used_tokens) * 100 / u64::from((*budget_tokens).max(1));
                let cause = match cause {
                    OverflowCause::SummaryFailed { error } => {
                        format!("这一步的摘要没做成：{error}")
                    }
                    OverflowCause::AutoCompactionStalled => {
                        "自动压缩已经停了：连续压缩没有收益，不再为它花钱".to_string()
                    }
                    OverflowCause::NothingToCompress => {
                        "没有可压的范围：历史整段都在保留的热区里（或只剩一条可压）".to_string()
                    }
                    OverflowCause::StillOverBudget => {
                        "压过之后仍超上限：固定的 system、工具声明与保留的那一段本身就占满了窗口"
                            .to_string()
                    }
                };
                format!(
                    "上下文装不下，这一步不发送请求：已用 {used_tokens} / 上限 {budget_tokens}（{percent}%）。\
                     原因：{cause}。\
                     怎么办：/compact 手动压缩、/clear 清空对话，或换一个上下文窗口更大的模型。"
                )
            }

            PromptText::FoldDigest { digest } => {
                let mut out = String::from(
                    "更早的对话已压缩：工具调用、工具输出与推理草稿已移除，以下保留对话正文（按来源标注）。\
                     原文可用 history_search 检索。\n",
                );
                for (kind, text) in &digest.kept {
                    // 来源标的就是模型协议那一侧的角色：注入类与业务消息在模型眼里也是用户侧
                    out.push_str(&format!("\n[{kind}] {text}\n"));
                }
                out.push_str(&format!(
                    "\n— 已移除 {} 条工具输出（{} 字节）、{} 段推理草稿",
                    digest.dropped_results, digest.dropped_bytes, digest.dropped_reasoning
                ));
                if digest.dropped_errors > 0 {
                    out.push_str(&format!("，其中 {} 条是错误输出", digest.dropped_errors));
                }
                out.push_str(&format!("；保留 {} 条对话正文", digest.kept.len()));
                out.push('。');
                out
            }

            PromptText::SummaryRequest => format!(
                concat!(
                    "Summarize the conversation above into a structured context checkpoint that another LLM will use to continue the work. The conversation may already contain a previous checkpoint; update it.

",
                    "Use this EXACT format:

",
                    "## Goal
[What the user is trying to accomplish]

",
                    "## Constraints & Preferences
- [Constraints/preferences/requirements from user, or (none)]

",
                    "## Progress
### Done
- [x] [Completed tasks/changes]
### In Progress
- [ ] [Current work]
### Blocked
- [Issues preventing progress, or (none)]

",
                    "## Key Decisions
- **[Decision]**: [Brief rationale]

",
                    "## Next Steps
1. [Ordered list of what should happen next]

",
                    "## Critical Context
- [Data, examples, file paths, error messages needed to continue]

",
                    "Update the previous checkpoint when one is present: preserve still-valid goals and constraints, merge duplicate progress, move completed work to Done, and remove stale next steps. Keep each section concise. Preserve exact file paths, function names, and error messages. Reference artifacts by path instead of copying full output."
                ),
            ),

            PromptText::SummaryRecentFiles { files } => format!(
                "Files read recently in this conversation: {}. Keep the relevant ones under \
                 Critical Context (paths only).",
                files.join(", ")
            ),

            PromptText::EarlierSummary { summary } => {
                format!("[Summary of earlier conversation: {summary}]")
            }

            PromptText::ReportChannelName => "send_to_main".to_string(),

            // ─── 通知与拒绝 ──────────────────────────────────────────────

            PromptText::FileNotRead => {
                "File has not been read by this agent. Use read_file first to see current content."
                    .to_string()
            }

            PromptText::FileModifiedSinceRead => format!(
                "File has been modified since last read. Re-read it with read_file before editing."
            ),

            PromptText::FileRangeUnseen { ranges } => {
                let shown: Vec<String> = ranges
                    .iter()
                    .map(|(start, end)| format!("{start}-{end}"))
                    .collect();
                format!(
                    "These lines of the file have not been read by this agent (only part of it was): {}. \
                     Re-read those lines with read_file before editing.",
                    shown.join(", ")
                )
            }

            PromptText::SubAgentState { state } => match state {
                SubAgentState::Standby => "子 agent 这一轮跑完，已回待机。".to_string(),
                SubAgentState::Failed => "子 agent 这一轮失败，已回待机。".to_string(),
                SubAgentState::Interrupted => {
                    "当前这一轮已被主 agent 打断，它已回待机、上下文保留。".to_string()
                }
                SubAgentState::Released => {
                    "已被主 agent 释放，不再是本会话的成员：上下文与它名下的后台任务一并收走，\
                     之后不能再给它派活。"
                        .to_string()
                }
            },

            PromptText::TaskInterruption { running } => {
                let lines: Vec<String> = running
                    .iter()
                    .map(|task| format!("- {}（{}）", task.summary, task.id))
                    .collect();
                format!(
                    "[system] daemon 退休：以下后台任务被中断，不会产生结果（客户端断开后进程退出）。\
                     需要时请重新运行：\n{}",
                    lines.join("\n")
                )
            }

            PromptText::TaskProgress { elapsed, tail } => format!("已运行 {elapsed}：{tail}"),

            PromptText::TaskAttention { elapsed, tail } => format!(
                "已运行 {elapsed}，仍无通知送达。最后几行输出：{tail}\n\
                 （任务还在跑，看一眼要不要停）"
            ),

            PromptText::TaskTimedOut { summary } => format!(
                "Background task timed out: {summary}\n\n（超过时限，已按执行器的停法停下）"
            ),
        }
    }
}

/// 环境块：工作目录、git、权限模式、子 agent 占用、IDE 上下文
fn environment_block(snapshot: &EnvironmentSnapshot) -> String {
    let mut s = String::from("<environment>\n");
    s.push_str(&format!("  working_dir: {}\n", snapshot.working_dir));
    if let Some(branch) = &snapshot.git_branch {
        let dirty = if snapshot.git_dirty_files > 0 {
            format!(" ({} uncommitted)", snapshot.git_dirty_files)
        } else {
            String::new()
        };
        s.push_str(&format!("  git_branch: {branch}{dirty}\n"));
    }
    let (mode, rule) = if snapshot.permission_bypass {
        ("bypass", "免打扰：ask 规则不再询问；deny 规则仍会拒绝")
    } else {
        ("default", "deny 规则会拒绝，ask 规则会打断询问")
    };
    s.push_str(&format!("  permission: {mode}（{rule}）\n"));
    if !snapshot.agents.is_empty() {
        s.push_str(&format!("  sub agents: {}\n", snapshot.agents));
    }
    if let Some(ide) = &snapshot.ide_context
        && !ide.trim().is_empty()
    {
        s.push('\n');
        s.push_str(ide.trim());
        s.push('\n');
    }
    s.push_str("</environment>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use wem_agent_core::model::vocabulary::Role;

    use wem_agent_core::agent::runtime::{
        AssembleRequest, AssemblyMode, ContextManager, ContextManagerConfig, ContextManagerInit,
        ContextProjector, ContextShared, DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS, FoldDigest, TaskLine,
    };
    use wem_agent_core::agent::tools::{AgentToolSet, ToolRegistry};

    use crate::agent::context::ContextManagerDeps;

    /// 装配后的注册表（与 SessionRegistry::assemble 同一条路）
    fn assembled_registry() -> ToolRegistry {
        let registry = ToolRegistry::new();
        crate::agent::tools::builtin::register(
            &registry,
            Arc::new(crate::agent::tools::NoHistory),
            Arc::new(crate::agent::storage::SharedSnapshots::in_memory()),
            Arc::new(DefaultPrompt),
            /* shell */ None,
        );
        registry
    }

    /// 模型实际看到的 system：走真实装配链路（预览 → pipeline → system::assemble），
    /// 守的是那一段，不是某个内部函数的输出
    fn assembled(registry: &Arc<ToolRegistry>) -> String {
        let deps = ContextManagerDeps {
            prompt: Arc::new(DefaultPrompt),
            probe: Arc::new(crate::agent::context::probe::FixedProbe::none()),
            catalog: crate::agent::catalog::snapshot::handle(Default::default()),
            config: ContextManagerConfig {
                include_environment: false,
                ..ContextManagerConfig::default()
            },
        };
        let cm = deps.born(
            ContextManagerInit {
                initial_context: Vec::new(),
                scope_cancel: tokio_util::sync::CancellationToken::new(),
            },
            ContextShared {
                recorder: Arc::new(wem_agent_core::agent::runtime::InMemoryRecorder::default()),
            },
        );
        let assembled = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime")
            .block_on(cm.assemble(
                AssembleRequest {
                    working_dir: std::path::PathBuf::from("/tmp/wem-test"),
                    step: 0,
                    model: String::new(),
                    system_prompt_override: None,
                    // 与循环同一条解析：全量名单、默认预算（这里只看 system 那一段）
                    tools: Arc::new(AgentToolSet::resolve(
                        registry,
                        None,
                        &[],
                        "test",
                        "",
                        DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS,
                    )),
                    context_budget_tokens: 1_000_000,
                    user_context: Default::default(),
                    roster_summary: String::new(),
                    permission_bypass: false,
                },
                AssemblyMode::Preview,
            ))
            .expect("preview assembles");
        ContextProjector
            .project(&assembled.context.expect("预览交回组合产物"))
            .system
    }

    /// 前缀缓存的前提：system 组装不随时间变化（时间戳已移出，时间走 current_time
    /// 工具），同一输入两次组装逐字节相等，且不含当天日期串
    #[test]
    fn system_is_byte_stable() {
        let registry = Arc::new(assembled_registry());
        let a = assembled(&registry);
        let b = assembled(&registry);
        assert_eq!(a, b);
        let today = chrono::Local::now().format("%Y-%m-%d").to_string();
        assert!(!a.contains(&today), "system 不应包含日期（时间戳已移出）");
    }

    /// MainIdentity、Rules、Safety 三句的身份：主 agent 看到自己的身份、规则、安全段
    #[test]
    fn main_system_carries_identity_rules_and_safety() {
        let registry = Arc::new(assembled_registry());
        let system = assembled(&registry);
        assert!(system.starts_with("You are Wem Agent"), "{system}");
        assert!(system.contains("## Behavior Rules"), "{system}");
        assert!(system.contains("## Safety"), "{system}");
    }

    /// 环境块：git 分支带未提交数、子 agent 占用、IDE 上下文按原样拼进去
    #[test]
    fn environment_block_renders_every_fact() {
        let block = |snapshot: &EnvironmentSnapshot| {
            DefaultPrompt.text(PromptText::EnvironmentBlock { snapshot })
        };
        let snapshot = EnvironmentSnapshot {
            working_dir: "/p".into(),
            git_branch: Some("main".into()),
            git_dirty_files: 3,
            permission_bypass: true,
            ide_context: Some("<wem_context source=\"ide\">active_file: a.rs</wem_context>".into()),
            agents: "1/10（1 idle 2m）".into(),
        };
        let text = block(&snapshot);
        assert!(
            text.starts_with("<environment>\n  working_dir: /p\n"),
            "{text}"
        );
        assert!(text.contains("git_branch: main (3 uncommitted)"), "{text}");
        assert!(
            text.contains("permission: bypass（免打扰：ask 规则不再询问"),
            "{text}"
        );
        assert!(text.contains("sub agents: 1/10"), "{text}");
        assert!(text.contains("active_file: a.rs"), "{text}");
        assert!(text.ends_with("</environment>"), "{text}");

        let plain = EnvironmentSnapshot {
            permission_bypass: false,
            ..snapshot
        };
        let text = block(&plain);
        assert!(
            text.contains("permission: default（deny 规则会拒绝，ask 规则会打断询问）"),
            "开关关着时不许说免打扰: {text}"
        );
        // 非 git 目录不渲染分支行
        let plain = EnvironmentSnapshot::default();
        let plain_block = block(&plain);
        assert!(!plain_block.contains("git_branch"));
        // IDE 上下文：有值渲染、None 与空白不产生空块
        assert!(!plain_block.contains("wem_context"), "无上下文时不渲染");
        let blank = EnvironmentSnapshot {
            ide_context: Some("   ".into()),
            ..Default::default()
        };
        assert!(!block(&blank).contains("wem_context"), "空白内容不渲染");
    }

    /// 环境变化段：包着 environment-update 标签，正文是去掉外层标签的环境块
    #[test]
    fn environment_update_wraps_the_bare_block() {
        let snapshot = EnvironmentSnapshot {
            working_dir: "/p".into(),
            ..Default::default()
        };
        let update = DefaultPrompt.text(PromptText::EnvironmentUpdate {
            snapshot: &snapshot,
        });
        assert!(
            update.starts_with("<environment-update>\n  working_dir: /p"),
            "{update}"
        );
        assert!(update.ends_with("</environment-update>"), "{update}");
        assert!(!update.contains("<environment>\n"), "不再套一层: {update}");
    }

    /// 身份段：子 agent 与复制 agent 各自说清任务、上级与回传通道
    #[test]
    fn identities_carry_task_parent_and_channel() {
        let sub = DefaultPrompt.text(PromptText::SubAgentIdentity {
            parent: "main",
            task_summary: "审查依赖",
        });
        assert!(sub.contains("dispatched by agent 'main'"), "{sub}");
        assert!(sub.contains("审查依赖"), "{sub}");
        assert!(sub.contains("send_to_main"), "{sub}");
        let copy = DefaultPrompt.text(PromptText::CopyIdentity {
            origin: "main",
            task_summary: "审查依赖",
        });
        assert!(copy.contains("COPY of agent 'main'"), "{copy}");
        assert!(copy.contains("审查依赖"), "{copy}");
        assert!(copy.contains("send_to_main"), "{copy}");
    }

    /// 回传通道的名字：工具注册用的那个名字（tool_allowlist 钉着两边一致）
    #[test]
    fn report_channel_name_is_the_tool_name() {
        assert_eq!(
            DefaultPrompt.text(PromptText::ReportChannelName),
            "send_to_main"
        );
    }

    /// 图片降级占位：说清是省略了图，不是空内容
    #[test]
    fn no_vision_support_says_the_image_was_omitted() {
        let text = DefaultPrompt.text(PromptText::NoVisionSupport);
        assert!(text.contains("image omitted"), "{text}");
        assert!(text.contains("no vision"), "{text}");
    }

    /// 每请求图片总量闸的占位：说清是图片太多，而不是空内容或图坏了
    #[test]
    fn too_many_images_placeholder_names_the_request_budget() {
        assert_eq!(
            DefaultPrompt.text(PromptText::ImageOmittedTooMany),
            "[image omitted: too many images in this request]"
        );
    }

    /// 重复结果的占位指回上文那一条原文
    #[test]
    fn repeat_result_stub_points_back_to_the_original() {
        assert_eq!(
            DefaultPrompt.text(PromptText::RepeatResultStub),
            "（与上文同一工具、同一参数的结果完全一致——文件未变，原文见上文那一条）"
        );
    }

    /// 丢失结果的占位点名那条调用的 id
    #[test]
    fn lost_result_placeholder_names_the_call() {
        assert_eq!(
            DefaultPrompt.text(PromptText::LostResultPlaceholder { tool_use_id: "t9" }),
            "[工具结果已丢弃：找不到对应的调用 t9]"
        );
    }

    /// 文件夹说明书：带来源路径分节，超限注明
    #[test]
    fn folder_doc_labels_sources_and_notes_truncation() {
        let entries = [
            (std::path::Path::new("/r/AGENTS.md"), "root rules"),
            (std::path::Path::new("/r/src/AGENTS.md"), "sub rules"),
        ];
        let doc = DefaultPrompt.text(PromptText::FolderDoc {
            entries: &entries,
            truncated: false,
        });
        assert!(doc.starts_with("## Folder Instructions\n"), "{doc}");
        assert!(doc.contains("\n### /r/AGENTS.md\nroot rules\n"), "{doc}");
        assert!(doc.contains("\n### /r/src/AGENTS.md\nsub rules\n"), "{doc}");
        let truncated = DefaultPrompt.text(PromptText::FolderDoc {
            entries: &entries,
            truncated: true,
        });
        assert!(truncated.contains("[truncated: instructions exceed 32 KB total]"));
    }

    /// 工具指南按名字分节
    #[test]
    fn tools_section_lists_each_guide_by_name() {
        let tools = DefaultPrompt.text(PromptText::ToolsSection {
            guides: &[("read_file", "读文件")],
        });
        assert!(tools.starts_with("## Available Tools\n"), "{tools}");
        assert!(tools.contains("\n### read_file\n读文件\n"), "{tools}");
    }

    /// 不完整调用带上每条错误
    #[test]
    fn tool_calls_incomplete_carries_every_error() {
        let incomplete = DefaultPrompt.text(PromptText::ToolCallsIncomplete { errors: "a；b" });
        assert!(incomplete.contains("已整批丢弃"), "{incomplete}");
        assert!(incomplete.contains("a；b"), "{incomplete}");
    }

    /// 取消的占位就是一个词
    #[test]
    fn cancelled_tool_result_is_a_plain_word() {
        assert_eq!(
            DefaultPrompt.text(PromptText::CancelledToolResult),
            "已取消"
        );
    }

    /// stop hook 的拒绝理由带来源前缀
    #[test]
    fn stop_hook_block_prefixes_the_reason() {
        assert_eq!(
            DefaultPrompt.text(PromptText::StopHookBlock {
                reason: "tests fail"
            }),
            "[stop hook] tests fail"
        );
    }

    /// 压缩压不动的警告要说清该怎么办
    #[test]
    fn compact_stalled_names_the_problem() {
        let text = DefaultPrompt.text(PromptText::CompactStalled);
        assert!(text.contains("压缩收益不足"), "{text}");
        assert!(text.contains("更大窗口"), "{text}");
    }

    /// 工具面变化列出增减
    #[test]
    fn tools_changed_lists_added_and_removed() {
        let changed = DefaultPrompt.text(PromptText::ToolsChanged {
            added: &["grep".to_string()],
            removed: &["read_file".to_string()],
        });
        assert!(changed.contains("新增：grep"), "{changed}");
        assert!(changed.contains("移除：read_file"), "{changed}");
    }

    /// 同名改定义（added 与 removed 同时出现）说「定义更新」，不再拆成新增+移除
    #[test]
    fn tools_changed_reports_same_name_definition_changes_as_updates() {
        let changed = DefaultPrompt.text(PromptText::ToolsChanged {
            added: &["read_file".to_string(), "grep".to_string()],
            removed: &["read_file".to_string()],
        });
        assert!(changed.contains("定义更新：read_file"), "{changed}");
        assert!(changed.contains("新增：grep"), "{changed}");
        assert!(!changed.contains("移除：read_file"), "{changed}");
    }

    /// 未知工具名的说明：形近名给最近邻建议（纠错模块出词），完全不像的点名可用清单；
    /// 没有可用工具时也不留一个空的清单
    #[test]
    fn unknown_tool_names_get_a_suggestion_or_the_available_list() {
        let available = [String::from("read_file"), String::from("shell_exec")];
        let hint = DefaultPrompt.text(PromptText::UnknownTool {
            name: "read_fil",
            available: &available,
        });
        assert!(hint.contains("read_file"), "建议应点名最近邻：{hint}");
        assert!(hint.contains("read_fil"), "要点名模型写的那一个：{hint}");

        assert_eq!(
            DefaultPrompt.text(PromptText::UnknownTool {
                name: "zzz",
                available: &available,
            }),
            "没有名为 'zzz' 的工具；可用的有：read_file、shell_exec"
        );
        assert_eq!(
            DefaultPrompt.text(PromptText::UnknownTool {
                name: "zzz",
                available: &[],
            }),
            "没有名为 'zzz' 的工具（本步没有可用工具）"
        );
    }

    /// 装不下的说明要能直接回答三个问题：超了多少、为什么压不下来、下一步动什么
    #[test]
    fn context_overflow_states_the_numbers_the_cause_and_the_way_out() {
        let overflow = |cause: OverflowCause| {
            DefaultPrompt.text(PromptText::ContextOverflow {
                overflow: &ContextOverflow {
                    used_tokens: 136_000,
                    budget_tokens: 100_000,
                    cause,
                },
            })
        };
        let failed = overflow(OverflowCause::SummaryFailed {
            error: "摘要生成超时（120s）".into(),
        });
        assert!(
            failed.contains("已用 136000 / 上限 100000（136%）"),
            "{failed}"
        );
        assert!(
            failed.contains("这一步的摘要没做成：摘要生成超时（120s）"),
            "{failed}"
        );

        let stalled = overflow(OverflowCause::AutoCompactionStalled);
        assert!(stalled.contains("自动压缩已经停了"), "{stalled}");

        let nothing = overflow(OverflowCause::NothingToCompress);
        assert!(nothing.contains("没有可压的范围"), "{nothing}");

        let still = overflow(OverflowCause::StillOverBudget);
        assert!(still.contains("压过之后仍超上限"), "{still}");

        for text in [&failed, &stalled, &nothing, &still] {
            assert!(text.contains("不发送请求"), "{text}");
            assert!(text.contains("/compact"), "{text}");
            assert!(text.contains("/clear"), "{text}");
            assert!(text.contains("更大的模型"), "{text}");
        }
    }

    /// 折叠摘要：正文按来源标注，尾部交代丢了什么、留了多少
    #[test]
    fn fold_digest_labels_prose_and_reports_the_loss() {
        let digest = FoldDigest {
            dropped_results: 2,
            dropped_bytes: 3000,
            dropped_errors: 1,
            dropped_reasoning: 1,
            kept: vec![
                (Role::User, "先看 a.rs".into()),
                (Role::Assistant, "结论：需要替换".into()),
            ],
        };
        let text = DefaultPrompt.text(PromptText::FoldDigest { digest: &digest });
        assert!(text.contains("[user] 先看 a.rs"), "{text}");
        assert!(text.contains("[assistant] 结论：需要替换"), "{text}");
        assert!(
            text.contains("已移除 2 条工具输出（3000 字节）、1 段推理草稿"),
            "{text}"
        );
        assert!(text.contains("其中 1 条是错误输出"), "{text}");
        assert!(text.contains("保留 2 条对话正文"), "{text}");
        assert!(text.contains("history_search"), "{text}");
    }

    /// 摘要指令：格式段在
    #[test]
    fn summary_request_carries_the_format() {
        let request = DefaultPrompt.text(PromptText::SummaryRequest);
        assert!(
            request.starts_with("Summarize the conversation above"),
            "{request}"
        );
        assert!(request.contains("Use this EXACT format"), "{request}");
        assert!(request.contains("## Goal"), "{request}");
        assert!(request.contains("## Next Steps"), "{request}");
    }

    /// 摘要产物写回历史时包一层说明
    #[test]
    fn earlier_summary_wraps_the_text() {
        assert_eq!(
            DefaultPrompt.text(PromptText::EarlierSummary { summary: "done" }),
            "[Summary of earlier conversation: done]"
        );
    }

    /// 摘要附带的最近文件：逗号分隔的路径清单，给下一手点名工作碰过的路径
    #[test]
    fn summary_recent_files_lists_the_paths() {
        let line = DefaultPrompt.text(PromptText::SummaryRecentFiles {
            files: &["a.rs".into(), "b.rs".into()],
        });
        assert!(line.contains("a.rs, b.rs"), "{line}");
        assert!(line.contains("Critical Context"), "{line}");
    }

    /// 被推迟的可选来源点名，并说清下一步会进
    #[test]
    fn sources_deferred_names_the_sources() {
        let text = DefaultPrompt.text(PromptText::SourcesDeferred {
            sources: &["mcp:demo".to_string()],
        });
        assert!(text.contains("mcp:demo"), "{text}");
        assert!(text.contains("下一步进"), "{text}");
    }

    /// 没读过：指路先 read_file
    #[test]
    fn file_not_read_points_to_read_file() {
        let unread = DefaultPrompt.text(PromptText::FileNotRead);
        assert!(unread.contains("read_file"), "{unread}");
    }

    /// 读后被改过：要求重读
    #[test]
    fn file_modified_since_read_asks_for_a_reread() {
        let modified = DefaultPrompt.text(PromptText::FileModifiedSinceRead);
        assert!(modified.contains("modified since last read"), "{modified}");
        assert!(modified.contains("read_file"), "{modified}");
    }

    /// 要改的行没读过：点名区间并指路 read_file
    #[test]
    fn file_range_unseen_names_the_missing_ranges() {
        let range = DefaultPrompt.text(PromptText::FileRangeUnseen {
            ranges: &[(3, 7), (12, 14)],
        });
        assert!(range.contains("3-7, 12-14"), "要点名要补读的区间: {range}");
        assert!(range.contains("read_file"), "{range}");
    }

    /// 退休交代：每条任务带摘要与 id
    #[test]
    fn task_interruption_lists_each_task_with_its_id() {
        let running = [TaskLine {
            summary: "cargo test",
            id: "main",
        }];
        let text = DefaultPrompt.text(PromptText::TaskInterruption { running: &running });
        assert!(text.starts_with("[system] daemon 退休"), "{text}");
        assert!(text.contains("- cargo test（main）"), "{text}");
    }

    /// 后台作业的进度与静默提醒带运行时长；超时带任务摘要
    #[test]
    fn task_notices_carry_elapsed_or_summary() {
        let progress = DefaultPrompt.text(PromptText::TaskProgress {
            elapsed: "2m",
            tail: "ok",
        });
        assert!(progress.contains("已运行 2m"), "{progress}");
        let attention = DefaultPrompt.text(PromptText::TaskAttention {
            elapsed: "10m",
            tail: "quiet",
        });
        assert!(attention.contains("已运行 10m"), "{attention}");
        assert!(attention.contains("quiet"), "{attention}");
        let timed_out = DefaultPrompt.text(PromptText::TaskTimedOut {
            summary: "慢命令"
        });
        assert!(
            timed_out.contains("Background task timed out: 慢命令"),
            "{timed_out}"
        );
    }

    /// 预算用完：点名上限，并让模型立刻收尾
    #[test]
    fn budget_exceeded_names_the_cap_and_asks_to_wrap_up() {
        let text = DefaultPrompt.text(PromptText::BudgetExceeded { cap: 120_000 });
        assert!(text.contains("120000"), "{text}");
        assert!(text.contains("立刻收尾"), "{text}");
    }

    /// 子 agent 状态通知只说状态与事实；用哪个工具在工具提示词里，不在这里重抄
    #[test]
    fn sub_agent_state_notices_state_only() {
        let states = [
            (SubAgentState::Standby, "待机"),
            (SubAgentState::Failed, "失败"),
            (SubAgentState::Interrupted, "打断"),
            (SubAgentState::Released, "释放"),
        ];
        let mut texts = Vec::new();
        for (state, fact) in states {
            let text = DefaultPrompt.text(PromptText::SubAgentState { state });
            assert!(text.contains(fact), "{fact} 应出现在正文：{text}");
            for tool in ["agent_list", "send_to_sub_agent", "release_agent"] {
                assert!(!text.contains(tool), "工具用法归工具提示词：{text}");
            }
            texts.push(text);
        }
        texts.sort();
        texts.dedup();
        assert_eq!(texts.len(), 4, "四种状态各有一句");
    }
}
