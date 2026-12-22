//! 产品默认措辞：AssemblyPrompt 的每一句与内核 LoopPrompt 的几句都在这里。
//! 改措辞只在这里改，trait 的方法名说明每一段在什么时机说。

use std::path::Path;

use wem_agent_core::agent::loop_prompt::LoopPrompt;
use wem_agent_core::agent::message::MessageKind;

use super::assembly::{
    AssemblyPrompt, ContextOverflow, EnvironmentSnapshot, FoldDigest, OverflowCause, SubAgentState,
    TaskLine,
};

pub struct DefaultPrompt;

impl LoopPrompt for DefaultPrompt {
    // ─── 注入提示 ────────────────────────────────────────────────

    fn tool_calls_incomplete(&self, errors: &str) -> String {
        format!(
            "上一条工具调用不完整，已整批丢弃且没有执行任何工具：{errors}。请重新发起调用；一次只调用一个工具，并确保参数是完整的 JSON 对象。"
        )
    }

    fn cancelled_tool_result(&self) -> String {
        "已取消".to_string()
    }

    fn stop_hook_block(&self, reason: &str) -> String {
        format!("[stop hook] {reason}")
    }

    fn budget_exceeded(&self, cap: u64) -> String {
        format!(
            "已到单次 Run token 预算上限（{cap}）。请立刻收尾：把手上的结论整理好，发给主 agent（子 agent 用 send_to_main 主动发一条消息，然后正常结束本轮），不要再开新动作"
        )
    }

    fn tools_changed(&self, added: &[String], removed: &[String]) -> String {
        let mut lines = Vec::new();
        if !added.is_empty() {
            lines.push(format!("新增：{}", added.join("、")));
        }
        if !removed.is_empty() {
            lines.push(format!("移除：{}", removed.join("、")));
        }
        format!(
            "本轮可用工具已变化（{}）。已移除的工具不要再调用；需要的能力看工具列表。",
            lines.join("；")
        )
    }
}

impl AssemblyPrompt for DefaultPrompt {
    /// 角色定义 + 工作目录。不放当前时间——秒级时间戳会让 system 每步都变、
    /// 前缀缓存永远命不中；时间由 current_time 工具自查
    fn main_identity(&self, working_dir: &Path) -> String {
        format!(
            "You are Wem Agent, an AI assistant embedded in the Wem knowledge folder.\n\
             You help users with coding, file operations, and shell commands.\n\n\
             ## Environment\n\
             - Working directory: {}",
            working_dir.display(),
        )
    }

    /// 复制子 agent 的身份段：上下文克隆自启动者当时的现场。与普通子 agent 的
    /// 差别必须说清楚，否则它会照启动者的自我认知行事
    fn copy_identity(&self, origin: &str, task_summary: &str) -> String {
        format!(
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
        )
    }

    /// 主 agent 完整版规则
    fn rules(&self) -> String {
        "## Behavior Rules\n\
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
            .to_string()
    }

    /// 子 agent 精简版：纪律随 override（子 agent 身份段）一起追加
    fn override_rules(&self) -> String {
        "## Behavior Rules\n\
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
            .to_string()
    }

    fn safety(&self) -> String {
        "## Safety\n\
         - Preserve existing file content unless explicitly asked to overwrite.\n\
         - Do not execute destructive shell commands (rm -rf, git push --force, etc.) without explaining the consequences.\n\
         - Report errors clearly with full context."
            .to_string()
    }

    /// 工具指南段。段首固定两条批量调用指示：独立调用同轮发；文件编辑合成一次
    /// apply_patch（拆成多个调用等于把同一件事重复付几轮请求钱）
    fn tools_section(&self, guides: &[(&str, &str)]) -> String {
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

    fn folder_doc(&self, entries: &[(&Path, &str)], truncated: bool) -> String {
        let mut out = String::from("## Folder Instructions\n");
        for (path, body) in entries {
            out.push_str(&format!("\n### {}\n{}\n", path.display(), body.trim_end()));
        }
        if truncated {
            out.push_str("\n[truncated: instructions exceed 32 KB total]\n");
        }
        out
    }

    fn environment_block(&self, snapshot: &EnvironmentSnapshot) -> String {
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

    /// 变化更新段：全量重述（项少、变化低频，差量化收益小）
    fn environment_update(&self, snapshot: &EnvironmentSnapshot) -> String {
        format!(
            "<environment-update>\n{}\n</environment-update>",
            self.environment_block(snapshot)
                .trim_start_matches("<environment>\n")
                .trim_end_matches("</environment>")
        )
    }

    fn compact_stalled(&self) -> String {
        "上下文压缩收益不足：多次压缩后仍接近窗口上限，建议切换更大窗口的模型或清理会话".to_string()
    }

    /// 四段：发生了什么（不发送）→ 已用 / 上限 → 为什么压不下来 → 怎么办
    fn context_overflow(&self, overflow: &ContextOverflow) -> String {
        let ContextOverflow {
            used_tokens,
            budget_tokens,
            cause,
        } = overflow;
        let percent = u64::from(*used_tokens) * 100 / u64::from((*budget_tokens).max(1));
        let cause = match cause {
            OverflowCause::SummaryFailed { error } => format!("这一步的摘要没做成：{error}"),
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

    fn file_not_read(&self) -> String {
        "File has not been read by this agent. Use read_file first to see current content."
            .to_string()
    }

    fn file_modified_since_read(&self, recorded: u64, current: u64) -> String {
        format!(
            "File has been modified since last read (size {recorded} → {current} bytes). \
             Re-read it with read_file before editing."
        )
    }

    fn fold_digest(&self, digest: &FoldDigest) -> String {
        let mut out = String::from(
            "更早的对话已压缩：工具调用、工具输出与推理草稿已移除，以下保留对话正文（按来源标注）。\
             原文可用 history_search 检索。\n",
        );
        for (kind, text) in &digest.kept {
            out.push_str(&format!("\n[{}] {}\n", source_label(kind), text));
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

    fn repeat_result_stub(&self) -> String {
        "（与上文同一工具、同一参数的结果完全一致——文件未变，原文见上文那一条）".to_string()
    }

    fn task_interruption(&self, running: &[TaskLine<'_>]) -> Option<String> {
        if running.is_empty() {
            return None;
        }
        let lines: Vec<String> = running
            .iter()
            .map(|task| format!("- {}（{}）", task.summary, task.id))
            .collect();
        Some(format!(
            "[system] daemon 退休：以下后台任务被中断，不会产生结果（客户端断开后进程退出）。\
             需要时请重新运行：\n{}",
            lines.join("\n")
        ))
    }

    fn task_progress(&self, elapsed: &str, tail: &str) -> String {
        format!("已运行 {elapsed}：{tail}")
    }

    fn task_attention(&self, elapsed: &str, tail: &str) -> String {
        format!(
            "已运行 {elapsed}，仍无通知送达。最后几行输出：{tail}\n\
             （任务还在跑，看一眼要不要停）"
        )
    }

    fn task_timed_out(&self, summary: &str) -> String {
        format!("Background task timed out: {summary}\n\n（超过时限，已按执行器的停法停下）")
    }

    fn sub_agent_state(&self, state: SubAgentState) -> String {
        match state {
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
        }
    }

    fn no_vision_support(&self) -> String {
        "[image omitted: this model has no vision support]".into()
    }

    fn report_channel_name(&self) -> &str {
        "send_to_main"
    }

    fn lost_result_placeholder(&self, tool_use_id: &str) -> String {
        format!("[工具结果已丢弃：找不到对应的调用 {tool_use_id}]")
    }

    fn summary_request(&self) -> String {
        format!(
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
        )
    }

    fn earlier_summary(&self, summary: &str) -> String {
        format!("[Summary of earlier conversation: {summary}]")
    }
}

/// 来源标签：让模型知道那句话是谁说的（折叠摘要内部用，不是 trait 的面）
fn source_label(kind: &MessageKind) -> &str {
    match kind {
        MessageKind::User => "user",
        MessageKind::Assistant => "assistant",
        MessageKind::Environment => "environment",
        MessageKind::Compact => "summary",
        MessageKind::Notice => "notice",
        MessageKind::ToolResult => "tool",
        MessageKind::Custom(label)
            if label.as_ref() == crate::agent::message_label::SUB_AGENT_REPORT =>
        {
            "subagent"
        }
        // 别的业务标签原样用它，业务自己认得
        MessageKind::Custom(label) => label,
    }
}

impl DefaultPrompt {
    /// 子 agent 身份段：被派出去执行任务的 agent，产出汇报给启动者。
    /// 业务自己拼（它知道父是谁、什么角色）；core 不认识这个概念
    pub fn sub_agent_identity(&self, parent: &str, task_summary: &str) -> String {
        format!(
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
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use wem_agent_core::agent::runtime::{
        ContextManager, ContextManagerInit, ContextPolicy, ContextProjector, PreviewRequest,
    };
    use wem_agent_core::agent::tools::ToolRegistry;

    use crate::agent::context::ContextManagerDeps;

    /// 装配后的注册表（与 SessionRegistry::assemble 同一条路）
    fn assembled_registry() -> ToolRegistry {
        let registry = ToolRegistry::new();
        crate::agent::tools::builtin::register(
            &registry,
            Arc::new(crate::agent::tools::NoHistory),
            Arc::new(crate::agent::storage::FileReadTracker::new()),
            Arc::new(crate::agent::storage::SharedSnapshots::in_memory()),
            Arc::new(DefaultPrompt),
            /* shell */ None,
        );
        registry
    }

    /// 模型实际看到的 system：走真实装配链路（preview → pipeline → system::assemble），
    /// 守的是那一段，不是某个内部函数的输出
    fn assembled(registry: &Arc<ToolRegistry>) -> String {
        let deps = ContextManagerDeps {
            prompt: Arc::new(DefaultPrompt),
            probe: Arc::new(crate::agent::context::probe::FixedProbe::none()),
            recorder: Arc::new(wem_agent_core::agent::runtime::InMemoryRecorder::default()),
            catalog: crate::agent::catalog::snapshot::handle(Default::default()),
        };
        let cm = deps.born(ContextManagerInit {
            initial_context: Vec::new(),
            scope_cancel: tokio_util::sync::CancellationToken::new(),
        });
        let preview = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("tokio runtime")
            .block_on(cm.preview(PreviewRequest {
                working_dir: std::path::PathBuf::from("/tmp/wem-test"),
                agent_id: String::new(),
                system_prompt_override: None,
                context_policy: ContextPolicy {
                    include_environment: false,
                    ..Default::default()
                },
                tools: Arc::clone(registry),
                tool_names: registry.all_names(),
                context_budget_tokens: 1_000_000,
                user_context: Default::default(),
                roster_summary: String::new(),
                permission_bypass: false,
            }))
            .expect("preview assembles");
        ContextProjector.project(&preview.context).system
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

    /// 身份段与规则段的身份：主 agent 看到自己的身份、规则、安全段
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
        let snapshot = EnvironmentSnapshot {
            working_dir: "/p".into(),
            git_branch: Some("main".into()),
            git_dirty_files: 3,
            permission_bypass: true,
            ide_context: Some("<wem_context source=\"ide\">active_file: a.rs</wem_context>".into()),
            agents: "1/10（1 idle 2m）".into(),
        };
        let block = DefaultPrompt.environment_block(&snapshot);
        assert!(
            block.starts_with("<environment>\n  working_dir: /p\n"),
            "{block}"
        );
        assert!(
            block.contains("git_branch: main (3 uncommitted)"),
            "{block}"
        );
        assert!(
            block.contains("permission: bypass（免打扰：ask 规则不再询问"),
            "{block}"
        );
        assert!(block.contains("sub agents: 1/10"), "{block}");
        assert!(block.contains("active_file: a.rs"), "{block}");
        assert!(block.ends_with("</environment>"), "{block}");

        let plain = EnvironmentSnapshot {
            permission_bypass: false,
            ..snapshot
        };
        let block = DefaultPrompt.environment_block(&plain);
        assert!(
            block.contains("permission: default（deny 规则会拒绝，ask 规则会打断询问）"),
            "开关关着时不许说免打扰: {block}"
        );
        // 非 git 目录不渲染分支行
        let plain = EnvironmentSnapshot::default();
        let plain_block = DefaultPrompt.environment_block(&plain);
        assert!(!plain_block.contains("git_branch"));
        // IDE 上下文：有值渲染、None 与空白不产生空块
        assert!(!plain_block.contains("wem_context"), "无上下文时不渲染");
        let blank = EnvironmentSnapshot {
            ide_context: Some("   ".into()),
            ..Default::default()
        };
        assert!(
            !DefaultPrompt
                .environment_block(&blank)
                .contains("wem_context"),
            "空白内容不渲染"
        );
    }

    /// 身份段：子 agent 与复制 agent 各自说清任务、上级与回传通道，全局助手带工作目录
    #[test]
    fn identities_carry_task_parent_and_channel() {
        let sub = DefaultPrompt.sub_agent_identity("main", "审查依赖");
        assert!(sub.contains("dispatched by agent 'main'"), "{sub}");
        assert!(sub.contains("审查依赖"), "{sub}");
        assert!(sub.contains("send_to_main"), "{sub}");
        let copy = DefaultPrompt.copy_identity("main", "审查依赖");
        assert!(copy.contains("COPY of agent 'main'"), "{copy}");
        assert!(copy.contains("审查依赖"), "{copy}");
        assert!(copy.contains("send_to_main"), "{copy}");
    }

    /// 占位与说明书的格式：重复结果指回上文、丢失结果点名调用 id、
    /// AGENTS.md 带来源路径且超限注明、工具指南按名字分节
    #[test]
    fn stubs_placeholders_and_folder_doc_are_worded() {
        assert_eq!(
            DefaultPrompt.repeat_result_stub(),
            "（与上文同一工具、同一参数的结果完全一致——文件未变，原文见上文那一条）"
        );
        assert_eq!(
            DefaultPrompt.lost_result_placeholder("t9"),
            "[工具结果已丢弃：找不到对应的调用 t9]"
        );
        let entries = [
            (std::path::Path::new("/r/AGENTS.md"), "root rules"),
            (std::path::Path::new("/r/src/AGENTS.md"), "sub rules"),
        ];
        let doc = DefaultPrompt.folder_doc(&entries, false);
        assert!(doc.starts_with("## Folder Instructions\n"), "{doc}");
        assert!(doc.contains("\n### /r/AGENTS.md\nroot rules\n"), "{doc}");
        assert!(doc.contains("\n### /r/src/AGENTS.md\nsub rules\n"), "{doc}");
        let truncated = DefaultPrompt.folder_doc(&entries, true);
        assert!(truncated.contains("[truncated: instructions exceed 32 KB total]"));
        let tools = DefaultPrompt.tools_section(&[("read_file", "读文件")]);
        assert!(tools.starts_with("## Available Tools\n"), "{tools}");
        assert!(tools.contains("\n### read_file\n读文件\n"), "{tools}");
    }

    /// 注入提示的措辞：不完整调用带上每条错误，工具面变化列出增减
    #[test]
    fn injected_notices_name_the_errors_and_tool_changes() {
        let incomplete = DefaultPrompt.tool_calls_incomplete("a；b");
        assert!(incomplete.contains("已整批丢弃"), "{incomplete}");
        assert!(incomplete.contains("a；b"), "{incomplete}");
        assert_eq!(DefaultPrompt.cancelled_tool_result(), "已取消");
        assert_eq!(
            DefaultPrompt.stop_hook_block("tests fail"),
            "[stop hook] tests fail"
        );
        assert!(DefaultPrompt.compact_stalled().contains("压缩收益不足"));
        let changed =
            DefaultPrompt.tools_changed(&["grep".to_string()], &["read_file".to_string()]);
        assert!(changed.contains("新增：grep"), "{changed}");
        assert!(changed.contains("移除：read_file"), "{changed}");
    }

    /// 装不下的说明要能直接回答三个问题：超了多少、为什么压不下来、下一步动什么
    #[test]
    fn context_overflow_states_the_numbers_the_cause_and_the_way_out() {
        let overflow = |cause: OverflowCause| {
            DefaultPrompt.context_overflow(&ContextOverflow {
                used_tokens: 136_000,
                budget_tokens: 100_000,
                cause,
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
                (MessageKind::User, "先看 a.rs".into()),
                (MessageKind::Assistant, "结论：需要替换".into()),
            ],
        };
        let text = DefaultPrompt.fold_digest(&digest);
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

    /// 摘要指令：格式段在，包装成对（文件轨迹行随机制一起删了，见 D 的取舍）
    #[test]
    fn summary_request_carries_the_format() {
        let request = DefaultPrompt.summary_request();
        assert!(
            request.starts_with("Summarize the conversation above"),
            "{request}"
        );
        assert!(request.contains("Use this EXACT format"), "{request}");
        assert!(request.contains("## Goal"), "{request}");
        assert!(request.contains("## Next Steps"), "{request}");
        assert_eq!(
            DefaultPrompt.earlier_summary("done"),
            "[Summary of earlier conversation: done]"
        );
    }

    /// 退休交代与后台提醒：任务带摘要与 id，提醒带运行时长
    #[test]
    fn task_notices_carry_summary_and_elapsed() {
        assert!(DefaultPrompt.task_interruption(&[]).is_none());
        let running = [TaskLine {
            summary: "cargo test",
            id: "main",
        }];
        let text = DefaultPrompt.task_interruption(&running).unwrap();
        assert!(text.starts_with("[system] daemon 退休"), "{text}");
        assert!(text.contains("- cargo test（main）"), "{text}");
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
            let text = DefaultPrompt.sub_agent_state(state);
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
