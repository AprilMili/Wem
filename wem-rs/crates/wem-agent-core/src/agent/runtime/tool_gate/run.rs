//! 执行 —— 并行池（路径相交的按声明顺序串成链）、执行本体（panic 隔离）、结果收尾。

use futures::{FutureExt, StreamExt};

use crate::agent::runtime::prompt_text::PromptText;
use crate::agent::runtime::tool_batch::MAX_TOOL_CONCURRENCY;
use crate::agent::tools::result::spill_limit_chars;
use crate::agent::tools::{AgentToolSet, ContextFacts, ToolContext, ToolResult};

use super::cleared_call::ClearedCall;
use super::gate::ToolGate;
use super::judge::Scheduled;
use super::outcome::{CallAudit, ToolCallOutcome, ToolFootprint, cancelled_outcome};
use super::schedule::shares_a_path;

impl ToolGate {
    /// 调度 + 执行。三条不变量：
    ///
    /// - 同路径相交的调用按声明顺序串行：后一条等前一条整个跑完（审批与执行）才
    ///   开始，要不要审批不影响它在链上的位置
    /// - 要审批的调用排成一列，按声明顺序逐个问——挂起槽只有一个，一次只问一个
    /// - 取消后不再开始新的调用：没拿到结果的由 fill_cancelled 补「已取消」
    ///
    /// 链上的后继拿到释放信号时若令牌已置位，执行那一步自己回「已取消」
    ///（见 run_cleared 与 ask_then_run）
    pub(super) async fn run_calls(
        &self,
        scheduled: &[Scheduled<'_>],
        tool_set: &AgentToolSet,
        working_dir: &std::path::Path,
        scope_id: &str,
        has_vision: bool,
    ) -> Vec<ToolCallOutcome> {
        // 账上标签的快照整批取一次（见 ContextFacts）：同批并行与排队等审批的
        // 调用看到同一份事实
        let context = ContextFacts::new(self.context_manager.tagged(None, None).await);
        // 要执行的调用按声明顺序排：被拒绝的不占链上的位置
        let runnable: Vec<(usize, &ToolFootprint)> = scheduled
            .iter()
            .enumerate()
            .filter_map(|(index, item)| item.footprint().map(|footprint| (index, footprint)))
            .collect();

        // 路径相交的调用串成一条链：后面的等前面的那条结束。释放凭据用 oneshot
        // 的发送端表示——它随先者的 future 结束（或被丢弃）一起失效，后来者拿到
        // Err 就往下走，取消时不会有谁挂在一条永远不来的信号上
        let mut releases: Vec<Vec<tokio::sync::oneshot::Sender<()>>> =
            runnable.iter().map(|_| Vec::new()).collect();
        let mut waits: Vec<Vec<tokio::sync::oneshot::Receiver<()>>> =
            runnable.iter().map(|_| Vec::new()).collect();
        for (later, (_, call)) in runnable.iter().enumerate() {
            for (earlier, (_, other)) in runnable[..later].iter().enumerate() {
                if shares_a_path(other, call) {
                    let (release, wait) = tokio::sync::oneshot::channel();
                    releases[earlier].push(release);
                    waits[later].push(wait);
                }
            }
        }

        // 两条道一起跑：不用问的进并行池（无序，上限 MAX_TOOL_CONCURRENCY），要问的
        // 排成一列按声明顺序逐个跑。链把两条道串在一起——要问的轮到之前先等自己的
        // 前序（前序可能是另一条道上的）
        let mut cleared = Vec::new();
        let mut asks = Vec::new();
        for (position, (index, _)) in runnable.iter().enumerate() {
            let gates = std::mem::take(&mut waits[position]);
            let holds = std::mem::take(&mut releases[position]);
            match &scheduled[*index] {
                Scheduled::Cleared { cleared: call } => cleared.push((call, gates, holds)),
                Scheduled::Ask { call, ask } => asks.push((call, ask, gates, holds)),
                // footprint() 只给要执行的两种调用，被拒绝的进不到这里
                Scheduled::Refused { .. } => {
                    unreachable!("refused calls are not scheduled for execution")
                }
            }
        }
        let mut cleared_futs = Vec::new();
        for (call, gates, holds) in cleared {
            // 快照是 Arc：每条调用各拿一份克隆，闭包move 走的是句柄不是整份数据
            let context = context.clone();
            cleared_futs.push(async move {
                // 凭据活到本次调用结束：链上的后来者据此才开始
                let _holds = holds;
                for gate in gates {
                    // 等前一条链上的调用结束：发送端丢了说明它已经结束
                    let _ = gate.await;
                }
                Some(
                    self.run_cleared(call, &context, tool_set, working_dir, scope_id, has_vision)
                        .await,
                )
            });
        }
        let mut ask_futs = Vec::new();
        for (call, ask, gates, holds) in asks {
            let context = context.clone();
            ask_futs.push(async move {
                let _holds = holds;
                for gate in gates {
                    let _ = gate.await;
                }
                self.ask_then_run(
                    call,
                    ask,
                    &context,
                    tool_set,
                    working_dir,
                    scope_id,
                    has_vision,
                )
                .await
            });
        }
        let pool = futures::stream::iter(cleared_futs).buffer_unordered(MAX_TOOL_CONCURRENCY);
        // buffered(1)：一次只跑一个（问一个跑一个），按声明顺序
        let queue = futures::stream::iter(ask_futs).buffered(1);

        let mut results = Vec::new();
        // 与取消赛跑。MCP 与网络类工具自己不看取消，这是它们唯一的可中断出口
        let mut stream = Box::pin(futures::stream::select(pool, queue));
        let cancelled = loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => break true,
                outcome = stream.next() => match outcome {
                    Some(Some(outcome)) => results.push(outcome),
                    // None = 这条没跑（审批窗口里取消），结果留给 fill_cancelled 补
                    Some(None) => {}
                    None => break false,
                },
            }
        };
        if cancelled {
            // 收下已就绪的结果，不阻塞；未完成的随流丢弃，IO 中的 future 放开即释放
            while let Some(ready) = stream.next().now_or_never() {
                let Some(item) = ready else { break };
                if let Some(outcome) = item {
                    results.push(outcome);
                }
            }
        }
        results
    }

    /// 第三种也是最后一步：执行本体 + 收尾 + 审计事实。全 crate 唯一调用工具
    /// 本体的地方——手里必须有一张已放行的凭据。
    ///
    /// 取消语义：凭据到手之后、本体开始之前恰好取消（审批放行与用户按 Esc 撞在
    /// 一起），工具一次也不调，结果按「已取消」交回；已经跑起来的取消听工具
    /// 自己的取消检查（ToolEnv.cancel）
    pub(super) async fn run_cleared(
        &self,
        cleared: &ClearedCall<'_>,
        context: &ContextFacts,
        tool_set: &AgentToolSet,
        working_dir: &std::path::Path,
        scope_id: &str,
        has_vision: bool,
    ) -> ToolCallOutcome {
        if self.cancel.is_cancelled() {
            return cancelled_outcome(
                cleared.id.clone(),
                cleared.name(),
                cleared.footprint.clone(),
                &self.components.prompt.text(PromptText::CancelledToolResult),
            );
        }
        let started = std::time::Instant::now();
        let hooks = self.hooks_snapshot();
        let ctx = self
            .build_tool_context(
                context,
                working_dir,
                scope_id,
                cleared.id.clone(),
                cleared.clearance.clone(),
                tool_set,
                has_vision,
            )
            .await;
        let name = cleared.name().to_string();
        let mut result = self.run_tool_body(cleared, &ctx).await;
        // 收尾（Post hook 回灌 + 超限落盘）与执行走同一份实现：审批后执行的那条
        // 路径若绕过它，hook 拦不住、大结果也不落盘
        result = self
            .finish_tool_result(&name, &cleared.args, &ctx, &hooks, result)
            .await;
        // 调用被自动纠正过（名字别名、参数修复、形状归一）而执行照常成功：结果尾部附
        // 说明与正确用法，模型下一轮自己改对，而不是每轮都靠兼容层兜底
        if let Some(note) = cleared.note.as_deref() {
            result.content.push_str(&format!(
                "\n\n[hint] 调用已被自动纠正（{note}），本次调用已按纠正后的形式执行。{}",
                crate::agent::tools::tool_args::usage_hint(cleared.entry.tool())
            ));
        }
        let summary = cleared.entry.tool().summary(&cleared.args, &result);
        ToolCallOutcome {
            id: cleared.id.clone(),
            result,
            summary,
            audit: CallAudit {
                tool: name,
                cleared: true,
                denial: None,
                elapsed_ms: Some(started.elapsed().as_millis() as u64),
                footprint: cleared.footprint.clone(),
            },
        }
    }

    /// 工具本体执行 + panic 隔离：单个工具 panic 不该拖垮整批与循环，转成普通
    /// 错误结果——配对、连续失败计数与界面展示全部照常
    async fn run_tool_body(&self, cleared: &ClearedCall<'_>, ctx: &ToolContext) -> ToolResult {
        match futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(
            cleared.entry.tool().execute(cleared.args.clone(), ctx),
        ))
        .await
        {
            Ok(result) => result,
            Err(payload) => {
                let reason = super::super::runtime_error::panic_message(&payload);
                tracing::error!(tool = %cleared.name(), reason = %reason, "tool panicked");
                ToolResult::error(format!(
                    "Tool '{}' panicked internally: {}",
                    cleared.name(),
                    reason
                ))
            }
        }
    }

    /// 工具结果收尾（两条执行路径共用）：PostToolUse hook 回灌 + 超大输出落盘。
    /// 落盘必须在 hook 之后——否则 hook 追加的检查输出不会进 artifact
    async fn finish_tool_result(
        &self,
        name: &str,
        args: &serde_json::Value,
        ctx: &ToolContext,
        hooks: &crate::agent::hook::HookEngine,
        mut result: ToolResult,
    ) -> ToolResult {
        // hook payload 的字段名是线上形状（session_id），值是业务给的关联键
        let session_id = &ctx.ident.scope_id;
        let working_dir = &ctx.env.working_dir;
        // 输出带尾部截断（全文可能上 MB，hook 只要判断结果）
        let output_tail = {
            let cap = result
                .content
                .floor_char_boundary(result.content.len().min(2_000));
            result.content[..cap].to_string()
        };
        let post_payload = serde_json::json!({
            "event": "post_tool_use",
            "session_id": session_id,
            "cwd": working_dir.to_string_lossy(),
            "tool": name,
            "tool_input": args,
            "tool_result": output_tail,
            "is_error": result.is_error(),
        });
        let post = hooks
            .run(
                crate::agent::hook::HookEvent::PostToolUse,
                Some(name),
                &post_payload,
            )
            .await;
        // 「改完自动检查」：hook 的输出作为附加内容回灌模型——
        // 检查失败的输出出现在该工具的结果里，模型下一轮据此修正
        if let Some(output) = post.output {
            result.content.push_str("\n\n[hook output]\n");
            result.content.push_str(&output);
        }
        if let Some(context) = post.additional_context {
            result.content.push_str("\n\n[hook context]\n");
            result.content.push_str(&context);
        }
        // 正文已经就是本会话的落盘产物时不再落盘：再落一次只会让模型在
        // artifact 之间循环（判据在结果上，见 ToolResult::from_artifact）
        if !result.from_artifact {
            // 阈值随窗口走：同一个固定值在小窗口上吃掉半壁、在大窗口上又太松
            let limit = spill_limit_chars(ctx.env.context_max);
            if result.content.chars().count() > limit {
                result.spill(self.components.artifacts.as_ref()).await;
            }
        }
        result
    }
}
