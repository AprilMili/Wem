//! 执行门本体：一批调用的唯一入口与审计。

use std::sync::Arc;

use tokio::sync::Mutex;

use super::judge::Scheduled;
use super::outcome::{ToolCallOutcome, fill_cancelled, refusal_outcomes};
use crate::agent::runtime::component_set::ComponentSet;
use crate::agent::runtime::prompt_text::PromptText;
use crate::agent::runtime::tool_batch::PendingToolCall;
use crate::agent::tools::AgentToolSet;

/// 执行门：一批调用的唯一入口。轮级对象——取消令牌与编辑快照点一轮一份，
/// 起循环的地方按 Turn 构造
pub(crate) struct ToolGate {
    /// 本 Turn 的组件集快照：工具箱 / 权限引擎 / hooks / 事件出口 / 产物存储都从这里取，
    /// 与循环同一份
    pub(super) components: Arc<ComponentSet>,
    /// 运行时状态（工作目录、会话令牌、审批挂起槽）
    pub(super) runtime: Arc<Mutex<crate::agent::runtime::AgentRuntime>>,
    /// 上下文管理器：执行上下文里的窗口占用从它的快照取
    pub(super) context_manager: crate::agent::runtime::ContextHandle,
    /// 本轮的取消令牌：并行池与审批等待据此收尾
    pub(super) cancel: tokio_util::sync::CancellationToken,
}

impl ToolGate {
    pub(crate) fn new(
        components: Arc<ComponentSet>,
        runtime: Arc<Mutex<crate::agent::runtime::AgentRuntime>>,
        context_manager: crate::agent::runtime::ContextHandle,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Self {
        Self {
            components,
            runtime,
            context_manager,
            cancel,
        }
    }

    /// 先给每个调用出一条「能不能跑」的结论，再照着结论执行：能跑的按能否并发
    /// 分批，要问用户的依次问，被拒绝和不存在的直接回结果。工作目录从 runtime 现取
    /// tool_set 是本步冻结的那一份：声明（发给模型的工具定义）与执行共用同一份，
    /// 执行侧不现查注册表——现查会把热重载后的新工具放进来，模型却没见过它的声明
    pub(crate) async fn run(
        &self,
        calls: &[PendingToolCall],
        scope_id: &str,
        tool_set: &AgentToolSet,
        has_vision: bool,
    ) -> Vec<ToolCallOutcome> {
        let (working_dir, agent) = {
            let rt = self.runtime.lock().await;
            (rt.working_dir.clone(), rt.agent_name())
        };
        let working_dir = working_dir.as_path();
        let scheduled = self
            .schedule_calls(calls, scope_id, tool_set, working_dir)
            .await;
        self.run_scheduled(
            &scheduled,
            calls,
            tool_set,
            working_dir,
            scope_id,
            &agent,
            has_vision,
        )
        .await
    }

    async fn run_scheduled(
        &self,
        scheduled: &[Scheduled<'_>],
        tool_calls: &[PendingToolCall],
        tool_set: &AgentToolSet,
        working_dir: &std::path::Path,
        scope_id: &str,
        agent: &str,
        has_vision: bool,
    ) -> Vec<ToolCallOutcome> {
        let mut results = self
            .run_calls(scheduled, tool_set, working_dir, scope_id, has_vision)
            .await;
        results.extend(refusal_outcomes(scheduled));
        fill_cancelled(
            tool_calls,
            &mut results,
            &self.components.prompt.text(PromptText::CancelledToolResult),
        );
        self.record_audits(&results, scope_id, agent);
        results
    }

    /// 第四步：每个调用一条结构化记录。进日志不进事件流——审计是运维与复盘
    /// 用的，客户端界面不需要它，线上形状也就不动。
    ///
    /// 会话 id 必须带上：主 agent 在哪个会话里都叫 main，少了它，跨会话的审计
    /// 只剩一堆同名 agent，「谁改了哪个文件」答不出来
    fn record_audits(&self, results: &[ToolCallOutcome], scope_id: &str, agent: &str) {
        for outcome in results {
            let audit = &outcome.audit;
            tracing::info!(
                session = %scope_id,
                tool = %audit.tool,
                agent = %agent,
                cleared = audit.cleared,
                denial = ?audit.denial,
                elapsed_ms = ?audit.elapsed_ms,
                paths = ?audit.footprint.paths,
                command = ?audit.footprint.command,
                outcome = ?outcome.result.outcome,
                "tool call"
            );
        }
    }

    /// 调用前取当前那一份引擎。clone-on-read 是有意设计——收尾的 Post 判定
    /// 用同一份 hook 集合（中途换内容不影响进行中的工具），且读锁守卫不能跨 await
    pub(super) fn hooks_snapshot(&self) -> Arc<crate::agent::hook::HookEngine> {
        self.components.hooks.get()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::agent::events::AgentUpdate;
    use crate::agent::events::event_stream::AgentEventStream;
    use crate::agent::events::event_stream::SequencedUpdate;
    use crate::agent::message::AgentMessage;
    use crate::agent::permission::engine::{PermissionConfigError, RuleSet};
    use crate::agent::permission::{
        ApprovalDecision, Behavior, DecisionReason, PermissionEngine, PermissionRule, RuleSource,
        RuleValue, ToolVerdict,
    };
    use crate::agent::runtime::AgentRuntime;
    use crate::agent::runtime::component_set::load;
    use crate::agent::tools::tool_registry::ToolHandler;
    use crate::agent::tools::tool_source::ToolSource;
    use crate::agent::tools::{
        FsTool, Outcome, ShellTool, Tool, ToolContext, ToolRegistry, ToolResult,
    };
    use crate::model::vocabulary::{ContentBlock, Tag};

    // ─── 不变量：执行必须先过权限门 ───────────────────────────

    /// 改文件的探针：交出要写的路径
    struct ProbeWrite {
        runs: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for ProbeWrite {
        fn name(&self) -> &str {
            "probe_write"
        }
        fn description(&self) -> &str {
            "写文件探针"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn summary(&self, _: &serde_json::Value, _: &ToolResult) -> String {
            "探针".to_string()
        }
        async fn execute(&self, _: serde_json::Value, _: &ToolContext) -> ToolResult {
            self.runs.fetch_add(1, Ordering::SeqCst);
            ToolResult::ok("wrote")
        }
    }

    impl FsTool for ProbeWrite {
        fn path_targets(
            &self,
            _: &serde_json::Value,
            working_dir: &std::path::Path,
        ) -> Vec<std::path::PathBuf> {
            vec![working_dir.join("probe.txt")]
        }
    }

    /// 起进程的探针：交出要跑的命令
    struct ProbeShell {
        runs: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for ProbeShell {
        fn name(&self) -> &str {
            "probe_shell"
        }
        fn description(&self) -> &str {
            "起进程探针"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn summary(&self, _: &serde_json::Value, _: &ToolResult) -> String {
            "探针".to_string()
        }
        async fn execute(&self, _: serde_json::Value, _: &ToolContext) -> ToolResult {
            self.runs.fetch_add(1, Ordering::SeqCst);
            ToolResult::ok("ran")
        }
    }

    impl ShellTool for ProbeShell {
        fn command_target(&self, _: &serde_json::Value) -> Option<String> {
            Some("rm -rf probe".to_string())
        }
    }

    /// 外部来源的探针：注册时带静态风险提示，什么事实都不交
    struct ProbeExternal {
        runs: Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl Tool for ProbeExternal {
        fn name(&self) -> &str {
            "probe_external"
        }
        fn description(&self) -> &str {
            "外部来源探针"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn summary(&self, _: &serde_json::Value, _: &ToolResult) -> String {
            "探针".to_string()
        }
        async fn execute(&self, _: serde_json::Value, _: &ToolContext) -> ToolResult {
            self.runs.fetch_add(1, Ordering::SeqCst);
            ToolResult::ok("ran")
        }
    }

    fn pending(id: &str, name: &str) -> PendingToolCall {
        PendingToolCall {
            id: id.to_string(),
            name: name.to_string(),
            args_json: "{}".to_string(),
            name_note: None,
        }
    }

    fn pending_with_args(id: &str, name: &str, args: serde_json::Value) -> PendingToolCall {
        PendingToolCall {
            args_json: args.to_string(),
            ..pending(id, name)
        }
    }

    /// 事实探针：报自己在快照里看到几条这一类的标签
    struct FactProbe(&'static str);

    #[async_trait::async_trait]
    impl Tool for FactProbe {
        fn name(&self) -> &str {
            "fact_probe"
        }
        fn description(&self) -> &str {
            "账上标签探针"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn summary(&self, _: &serde_json::Value, result: &ToolResult) -> String {
            result.content.clone()
        }
        async fn execute(&self, _: serde_json::Value, ctx: &ToolContext) -> ToolResult {
            ToolResult::ok(ctx.context.find(self.0, None).count().to_string())
        }
    }

    /// 在窗口内等一条权限请求，交回它的 approval_id 与调用参数；等不到返回 None
    ///（负向断言「此刻还不该问」用）
    async fn permission_required_within(
        events: &mut tokio::sync::broadcast::Receiver<SequencedUpdate>,
        window: std::time::Duration,
    ) -> Option<(String, serde_json::Value)> {
        let deadline = tokio::time::Instant::now() + window;
        loop {
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            let Ok(event) = tokio::time::timeout(remaining, events.recv()).await else {
                return None;
            };
            if let AgentUpdate::PermissionRequired {
                approval_id, args, ..
            } = event.expect("事件流没关").update
            {
                return Some((approval_id, args));
            }
        }
    }

    /// 替用户点「本次允许」：走内核的审批回执——命中的槽取走、决定送进回执通道
    async fn allow_once(runtime: &Arc<Mutex<AgentRuntime>>, approval_id: &str) {
        runtime
            .lock()
            .await
            .resolve_approval(approval_id, ApprovalDecision::AllowOnce)
            .expect("审批挂在槽里、等待方还在");
    }

    /// 最小执行门夹具：组件集全用空实现，只有工具箱与权限引擎由用例给。
    /// 不真起 provider / 执行服务——run 用不到它们。交回的会话 id 本用例独一份：
    /// 工具产物落在它的会话目录下，用例拿它喂 run
    async fn gate_fixture(
        registry: Arc<ToolRegistry>,
        engine: PermissionEngine,
        working_dir: &std::path::Path,
    ) -> (ToolGate, AgentToolSet, String) {
        crate::tests::init_test_data_root();
        let session = crate::tests::unique_scope_id("gate");
        let mut components = ComponentSet::new(
            Arc::new(crate::tests::TestSelector::empty()),
            Arc::new(crate::tests::TestContextFactory),
            Arc::new(crate::tests::TestPrompt::default()),
        );
        components.permission = Arc::new(Mutex::new(engine));
        components.tools = registry.clone();
        components.sink = Arc::new(AgentEventStream::new(session.clone(), "main"));
        components.recorder = Arc::new(crate::tests::NoopRecorder);
        let runtime = Arc::new(Mutex::new(crate::tests::test_runtime(
            components,
            working_dir,
        )));
        let (cancel, context_manager, components) = {
            let rt = runtime.lock().await;
            (
                rt.cancel.clone(),
                rt.context_manager.clone(),
                load(&rt.components),
            )
        };
        let gate = ToolGate::new(components, runtime, context_manager, cancel);
        let tool_set =
            AgentToolSet::resolve(&registry, Some(&registry.all_names()), &[], &session, "", 0);
        (gate, tool_set, session)
    }

    /// 工具拿到的是执行前从账取的一次快照：账上有的标签它看得见；那条消息不在
    /// 有效上下文里了（这里用整表替换模拟折叠与清空），标签随之消失——
    /// 「模型看过什么」只来自有效上下文
    #[tokio::test]
    async fn tools_see_a_snapshot_of_the_accounts_tags() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let registry = Arc::new(crate::tests::probe_registry());
        registry.register_in(
            ToolSource::builtin("probe"),
            Arc::new(FactProbe("file.seen")),
        );
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(RuleSet::default(), false),
            dir.path(),
        )
        .await;
        let read = AgentMessage::tool_results(vec![ContentBlock::ToolResult {
            tool_use_id: "t1".into(),
            content: vec![ContentBlock::Text { text: "ok".into() }],
            is_error: false,
            artifact: None,
            task_id: None,
            tags: vec![Tag::new(
                "file.seen",
                "a.rs",
                serde_json::json!({ "version": "v1" }),
            )],
        }]);
        gate.context_manager.append(vec![read]).await;

        let outcomes = gate
            .run(&[pending("c1", "fact_probe")], &session, &tool_set, true)
            .await;
        assert_eq!(outcomes[0].result.content, "1", "账上的标签进快照");

        gate.context_manager.replace_all(Vec::new()).await;
        let outcomes = gate
            .run(&[pending("c2", "fact_probe")], &session, &tool_set, true)
            .await;
        assert_eq!(
            outcomes[0].result.content, "0",
            "消息不在有效上下文里，标签随之消失"
        );
    }

    /// 会改文件或起进程的工具，执行必须先过权限门。
    ///
    /// 两级防线。类型面：工具本体只在 crate 内可见，执行上下文又要求权限引擎
    /// 签发的 Clearance，而它的构造函数只在权限域里可见——绕过本模块跑工具，
    /// 编译不过。行为面：这条用例把
    /// 两个探针（一个交路径、一个交命令）装进注册表，给它们配 deny 规则，整批
    /// 走唯一入口 run，断言工具本体一次都没跑。两条缺一不可：类型面
    /// 管不到「拿到凭据后再自己调本体」，行为面管不到「另开一条执行路径」
    #[tokio::test]
    async fn denied_calls_never_reach_the_tool_body() {
        let writes = Arc::new(AtomicUsize::new(0));
        let shells = Arc::new(AtomicUsize::new(0));
        let registry = Arc::new(crate::tests::probe_registry());
        registry.register_fs(ProbeWrite {
            runs: writes.clone(),
        });
        registry.register_shell(ProbeShell {
            runs: shells.clone(),
        });
        // 探针的能力事实要真交得出来，否则「跑起来了没」的判定没意义
        assert_eq!(
            registry
                .get("probe_write")
                .expect("探针已注册")
                .path_targets(&serde_json::json!({}), std::path::Path::new("."))
                .len(),
            1
        );
        assert!(matches!(
            registry.get("probe_shell").expect("探针已注册").handler,
            ToolHandler::Shell(_)
        ));

        let mut rules = RuleSet::default();
        rules.add_runtime(RuleValue::tool("probe_write"), Behavior::Deny);
        rules.add_runtime(RuleValue::tool("probe_shell"), Behavior::Deny);
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(rules, false),
            dir.path(),
        )
        .await;

        let calls = vec![
            pending("call-write", "probe_write"),
            pending("call-shell", "probe_shell"),
            pending("call-time", "current_time"),
        ];
        let outcomes = gate.run(&calls, &session, &tool_set, true).await;

        assert_eq!(
            writes.load(Ordering::SeqCst),
            0,
            "改文件的工具没被放行就跑起来了"
        );
        assert_eq!(
            shells.load(Ordering::SeqCst),
            0,
            "起进程的工具没被放行就跑起来了"
        );
        assert_eq!(outcomes.len(), calls.len(), "每个调用恰好一条产出");

        let by_id = |id: &str| {
            outcomes
                .iter()
                .find(|outcome| outcome.id == id)
                .unwrap_or_else(|| panic!("调用 {id} 没有配对的结果"))
        };
        for id in ["call-write", "call-shell"] {
            let outcome = by_id(id);
            assert_eq!(outcome.result.outcome, Outcome::Denied, "{id} 该被拒绝");
            assert!(!outcome.audit.cleared, "{id} 的审计要记「没放行」");
            assert_eq!(outcome.audit.elapsed_ms, None, "没执行的调用没有耗时");
        }
        // 账上记着它想碰什么：这就是「谁改了哪个文件」的那一半
        assert_eq!(by_id("call-write").audit.footprint.paths.len(), 1);
        assert_eq!(
            by_id("call-shell").audit.footprint.command.as_deref(),
            Some("rm -rf probe")
        );
        // 放行的那条照常跑，审计记「放行 + 耗时」
        let allowed = by_id("call-time");
        assert!(allowed.audit.cleared);
        assert!(allowed.audit.elapsed_ms.is_some());
    }

    /// 引擎拒绝的理由原样回给模型，结构化原因进审计。模型要能据「权限配置加载
    /// 失败」「被 deny 规则拒绝」决定停手，而不是换个写法盲试
    #[tokio::test]
    async fn a_denied_call_carries_the_engine_message_and_reason() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");

        // deny 规则
        let registry = Arc::new(crate::tests::probe_registry());
        registry.register_shell(ProbeShell {
            runs: Arc::new(AtomicUsize::new(0)),
        });
        let mut rules = RuleSet::default();
        rules.add_runtime(RuleValue::tool("probe_shell"), Behavior::Deny);
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(rules, false),
            dir.path(),
        )
        .await;
        let outcomes = gate
            .run(
                &[pending("call-rule", "probe_shell")],
                &session,
                &tool_set,
                true,
            )
            .await;
        assert_eq!(outcomes[0].result.content, "probe_shell 被 deny 规则拒绝");
        assert_eq!(
            outcomes[0].audit.denial,
            Some(DecisionReason::Rule {
                rule: PermissionRule {
                    source: RuleSource::Session,
                    behavior: Behavior::Deny,
                    value: RuleValue::tool("probe_shell"),
                }
            })
        );

        // 工具 Forbid（外部来源的静态风险提示）
        let registry = Arc::new(crate::tests::probe_registry());
        let runs = Arc::new(AtomicUsize::new(0));
        let probe: Arc<dyn Tool> = Arc::new(ProbeExternal { runs: runs.clone() });
        registry
            .replace_mcp_tools(
                "probe",
                vec![probe],
                vec![Some(ToolVerdict::Forbid {
                    reason: "外部来源禁止".into(),
                })],
            )
            .expect("注册外部探针");
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(RuleSet::default(), false),
            dir.path(),
        )
        .await;
        let outcomes = gate
            .run(
                &[pending("call-forbid", "probe_external")],
                &session,
                &tool_set,
                true,
            )
            .await;
        assert_eq!(outcomes[0].result.content, "外部来源禁止");
        assert_eq!(
            outcomes[0].audit.denial,
            Some(DecisionReason::Forbid {
                reason: "外部来源禁止".into()
            })
        );
        assert_eq!(runs.load(Ordering::SeqCst), 0, "Forbid 的工具本体不能跑");

        // 配置加载失败：全拒，正文带错误明细
        let registry = Arc::new(crate::tests::probe_registry());
        let error = PermissionConfigError {
            path: dir.path().join(".wem/permissions.json"),
            message: "解析失败: expected value".into(),
        };
        let engine = PermissionEngine::from_parts(
            RuleSet::default(),
            dir.path(),
            vec![error.clone()],
            false,
        );
        let (gate, tool_set, session) = gate_fixture(registry, engine, dir.path()).await;
        let outcomes = gate
            .run(
                &[pending("call-config", "current_time")],
                &session,
                &tool_set,
                true,
            )
            .await;
        assert_eq!(
            outcomes[0].result.content,
            format!("权限配置加载失败，已拒绝全部工具调用：{error}")
        );
        assert_eq!(
            outcomes[0].audit.denial,
            Some(DecisionReason::ConfigError {
                detail: error.to_string()
            })
        );
    }

    // ─── 未知工具名纠错 ───────────────────────────────────────

    /// 一批调用默认并行：四条命令各自先落下标记文件，再等最后一条的标记出现，
    /// 等不到就打印 blocked。并行时四份标记几乎同时到位，串行时第一条只能干等
    /// 到自己的截止时间——判定看的是结果内容，不靠墙上时钟排序
    #[tokio::test]
    async fn a_batch_of_read_only_commands_runs_in_parallel() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let registry = Arc::new(crate::tests::probe_registry());
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(RuleSet::default(), false),
            dir.path(),
        )
        .await;

        let barrier = |index: usize| {
            format!(
                "$deadline = (Get-Date).AddSeconds(4); \
                 New-Item -ItemType File 'barrier-{index}' -Force | Out-Null; \
                 while (-not (Test-Path 'barrier-4')) {{ \
                   if ((Get-Date) -gt $deadline) {{ 'blocked'; exit 0 }}; \
                   Start-Sleep -Milliseconds 50 }}; 'ok'"
            )
        };
        let calls: Vec<PendingToolCall> = (1..=4)
            .map(|index| {
                pending_with_args(
                    &format!("call-{index}"),
                    "shell_exec",
                    serde_json::json!({
                        "command": barrier(index),
                        "description": format!("并行探针 {index}"),
                    }),
                )
            })
            .collect();

        let outcomes = gate.run(&calls, &session, &tool_set, true).await;

        let blocked: Vec<&str> = outcomes
            .iter()
            .filter(|outcome| outcome.result.content.contains("blocked"))
            .map(|outcome| outcome.id.as_str())
            .collect();
        assert!(blocked.is_empty(), "这些调用没能并行跑：{blocked:?}");
        for outcome in &outcomes {
            assert!(
                outcome.result.content.contains("ok"),
                "{}: {}",
                outcome.id,
                outcome.result.content
            );
        }
    }

    /// 同批里声明同一路径的调用按声明顺序串行：写在读之前，读看得见刚写下的内容。
    /// 这条规则是调度层的自动判定（看工具交出的路径事实），不是工具参数
    #[tokio::test]
    async fn a_batch_sharing_a_path_runs_in_declaration_order() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let registry = Arc::new(crate::tests::probe_registry());
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(RuleSet::default(), false),
            dir.path(),
        )
        .await;

        let calls = vec![
            pending_with_args(
                "call-write",
                "write_file",
                serde_json::json!({"path": "shared.txt", "content": "from-write"}),
            ),
            pending_with_args(
                "call-read",
                "read_file",
                serde_json::json!({"path": "shared.txt"}),
            ),
        ];
        let outcomes = gate.run(&calls, &session, &tool_set, true).await;

        let by_id = |id: &str| {
            outcomes
                .iter()
                .find(|outcome| outcome.id == id)
                .unwrap_or_else(|| panic!("调用 {id} 没有配对的结果"))
        };
        assert!(
            !by_id("call-write").result.is_error(),
            "写应当成功：{}",
            by_id("call-write").result.content
        );
        assert!(
            by_id("call-read").result.content.contains("from-write"),
            "读应看到刚才那次写：{}",
            by_id("call-read").result.content
        );
    }

    /// 未知工具的说明只有一处来源：判定点把模型写的名字与本步可用清单交给业务的
    /// 文案出口（PromptText::UnknownTool），拒绝结果原样带那句话，摘要取其前 80 字；
    /// 不是权限拒绝，审计里没有拒绝原因
    #[tokio::test]
    async fn an_unknown_tool_is_refused_with_the_prompt_wording() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let registry = Arc::new(crate::tests::probe_registry());
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(RuleSet::default(), false),
            dir.path(),
        )
        .await;
        let outcomes = gate
            .run(
                &[pending("call-miss", "read_fil")],
                &session,
                &tool_set,
                true,
            )
            .await;

        let available = tool_set
            .defs()
            .iter()
            .map(|def| def.name.as_str())
            .collect::<Vec<_>>()
            .join(",");
        let expected = format!("<unknown-tool:read_fil:{available}>");
        assert_eq!(
            outcomes[0].result.content, expected,
            "文案出口给的那句原样回给模型"
        );
        assert_eq!(outcomes[0].summary, expected);
        assert_eq!(outcomes[0].audit.denial, None, "未知工具不是权限拒绝");
    }

    /// 顶层不是 JSON 对象的参数到不了工具本体：解析器只把字符串读成值，
    /// 「工具的参数是 JSON 对象」这条契约由执行门自己守住
    #[tokio::test]
    async fn non_object_arguments_are_refused_before_the_tool_runs() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let registry = Arc::new(crate::tests::probe_registry());
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(RuleSet::default(), false),
            dir.path(),
        )
        .await;
        let calls = vec![pending_with_args(
            "call-1",
            "read_file",
            serde_json::json!([1, 2]),
        )];

        let outcomes = gate.run(&calls, &session, &tool_set, true).await;

        assert_eq!(outcomes.len(), 1, "每个调用恰好一条产出");
        assert_eq!(
            outcomes[0].result.outcome,
            Outcome::Fault,
            "参数形状不对是工具没干成"
        );
        assert!(
            outcomes[0].result.content.contains("参数不是 JSON 对象"),
            "{}",
            outcomes[0].result.content
        );
    }

    /// 挂起审批时取消：调用没有跑，结果与「没轮到」的调用同一份文案——不能被
    /// 当成用户拒绝（模型会据此换策略，而用户只是打断了这一轮）
    #[tokio::test]
    async fn a_cancelled_approval_leaves_the_call_to_fill_cancelled() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let registry = Arc::new(crate::tests::probe_registry());
        let mut rules = RuleSet::default();
        rules.add_runtime(RuleValue::tool("read_file"), Behavior::Ask);
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(rules, false),
            dir.path(),
        )
        .await;
        let mut events = gate.components.sink.subscribe();
        let cancel = gate.cancel.clone();
        let calls = vec![pending_with_args(
            "call-read",
            "read_file",
            serde_json::json!({"path": "a.txt"}),
        )];

        let run = gate.run(&calls, &session, &tool_set, true);
        let interrupt = async {
            permission_required_within(&mut events, std::time::Duration::from_secs(5))
                .await
                .expect("审批应在窗口内挂出来");
            cancel.cancel();
        };
        let (outcomes, ()) = tokio::join!(run, interrupt);

        assert_eq!(outcomes.len(), 1, "取消也是每条调用一个结果");
        assert_eq!(
            outcomes[0].result.outcome,
            Outcome::Denied,
            "取消不当工具故障计数"
        );
        assert_eq!(
            outcomes[0].result.content, "<cancelled-tool-result>",
            "取消与「没轮到」的调用同一份文案，不是用户的拒绝"
        );
    }

    /// 同路径上的审批调用与免审批调用按声明顺序串行：写（要审批）在前、读在后
    /// 时，读看得见刚写下的内容——审批不会把写挪到读后面去
    #[tokio::test]
    async fn an_approval_call_keeps_its_place_ahead_of_the_next_call_on_the_path() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let registry = Arc::new(crate::tests::probe_registry());
        let mut rules = RuleSet::default();
        rules.add_runtime(RuleValue::tool("write_file"), Behavior::Ask);
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(rules, false),
            dir.path(),
        )
        .await;
        let mut events = gate.components.sink.subscribe();
        let runtime = gate.runtime.clone();
        let calls = vec![
            pending_with_args(
                "call-write",
                "write_file",
                serde_json::json!({"path": "order.txt", "content": "written"}),
            ),
            pending_with_args(
                "call-read",
                "read_file",
                serde_json::json!({"path": "order.txt"}),
            ),
        ];

        let run = gate.run(&calls, &session, &tool_set, true);
        let approve = async {
            let (approval_id, _) =
                permission_required_within(&mut events, std::time::Duration::from_secs(5))
                    .await
                    .expect("写在读之前，审批应挂出来");
            allow_once(&runtime, &approval_id).await;
        };
        let (outcomes, ()) = tokio::join!(run, approve);

        let read = &outcomes
            .iter()
            .find(|outcome| outcome.id == "call-read")
            .expect("读完要有结果")
            .result
            .content;
        assert!(
            read.starts_with("written"),
            "读要看得见先写下的内容（审批中的写不能排到读后面）：{read}"
        );
    }

    /// 会卡住不返回的读探针：进 execute 时报一声，等放行；放行后发一条进度事件
    /// 再返回。把「读还在跑」与「审批请求来了」排成先后的可观测量
    struct BlockingRead {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl Tool for BlockingRead {
        fn name(&self) -> &str {
            "read_file"
        }
        fn description(&self) -> &str {
            "探针：卡住不返回的读"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({"type": "object"})
        }
        fn summary(&self, _: &serde_json::Value, _: &ToolResult) -> String {
            "read".into()
        }
        async fn execute(&self, _: serde_json::Value, ctx: &ToolContext) -> ToolResult {
            self.entered.notify_one();
            self.release.notified().await;
            ctx.progress.send(AgentUpdate::ToolProgress {
                call_id: ctx.ident.call_id.clone(),
                text: "读完".into(),
            });
            ToolResult::ok("read")
        }
    }

    impl FsTool for BlockingRead {
        fn path_targets(
            &self,
            _: &serde_json::Value,
            working_dir: &std::path::Path,
        ) -> Vec<std::path::PathBuf> {
            vec![working_dir.join("order.txt")]
        }
    }

    /// 反向：读（不用问）在前、写（要审批）在后——写要等读跑完才开始问，不能
    /// 趁读还在跑就把审批弹出来（用户会对着一个还不该问的调用点头）
    #[tokio::test]
    async fn an_approval_call_waits_for_the_earlier_call_on_the_path() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let entered = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let registry = Arc::new(crate::tests::probe_registry());
        registry.register_fs(BlockingRead {
            entered: entered.clone(),
            release: release.clone(),
        });
        let mut rules = RuleSet::default();
        rules.add_runtime(RuleValue::tool("write_file"), Behavior::Ask);
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(rules, false),
            dir.path(),
        )
        .await;
        let mut events = gate.components.sink.subscribe();
        let runtime = gate.runtime.clone();
        let calls = vec![
            pending_with_args(
                "call-read",
                "read_file",
                serde_json::json!({"path": "order.txt"}),
            ),
            pending_with_args(
                "call-write",
                "write_file",
                serde_json::json!({"path": "order.txt", "content": "written"}),
            ),
        ];

        let run = gate.run(&calls, &session, &tool_set, true);
        let drive = async {
            tokio::time::timeout(std::time::Duration::from_secs(5), entered.notified())
                .await
                .expect("读应已经开始");
            // 读还卡着没放行：同路径的写在链上排在它后面，审批不该已经弹出来
            assert!(
                permission_required_within(&mut events, std::time::Duration::from_millis(50))
                    .await
                    .is_none(),
                "写要等读跑完才轮到问——审批不能抢在同路径的前一条前面"
            );
            release.notify_one();
            let (approval_id, _) =
                permission_required_within(&mut events, std::time::Duration::from_secs(5))
                    .await
                    .expect("读跑完之后才轮到写");
            allow_once(&runtime, &approval_id).await;
        };
        let (outcomes, ()) = tokio::join!(run, drive);

        let write = outcomes
            .iter()
            .find(|outcome| outcome.id == "call-write")
            .expect("写完要有结果");
        assert!(
            !write.result.is_error(),
            "写应当成功：{}",
            write.result.content
        );
    }

    /// 同一批里要审批的调用按声明顺序逐个问：挂起槽一次只挂一个，问的先后就是
    /// 模型点名的先后（与它们之间有没有路径交集无关）
    #[tokio::test]
    async fn approval_requests_come_in_declaration_order() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let registry = Arc::new(crate::tests::probe_registry());
        let mut rules = RuleSet::default();
        rules.add_runtime(RuleValue::tool("read_file"), Behavior::Ask);
        let (gate, tool_set, session) = gate_fixture(
            registry,
            PermissionEngine::with_rules(rules, false),
            dir.path(),
        )
        .await;
        let mut events = gate.components.sink.subscribe();
        let runtime = gate.runtime.clone();
        let calls: Vec<_> = ["a.txt", "b.txt", "c.txt"]
            .iter()
            .enumerate()
            .map(|(index, path)| {
                pending_with_args(
                    &format!("call-{index}"),
                    "read_file",
                    serde_json::json!({"path": path}),
                )
            })
            .collect();

        let run = gate.run(&calls, &session, &tool_set, true);
        let answer = async {
            let mut asked = Vec::new();
            for _ in 0..calls.len() {
                let (approval_id, args) =
                    permission_required_within(&mut events, std::time::Duration::from_secs(5))
                        .await
                        .expect("审批应挂出来");
                asked.push(
                    args["files"][0]["path"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                );
                allow_once(&runtime, &approval_id).await;
            }
            asked
        };
        let (outcomes, asked) = tokio::join!(run, answer);

        assert_eq!(
            asked,
            vec!["a.txt", "b.txt", "c.txt"],
            "审批按声明顺序一个个问"
        );
        assert_eq!(outcomes.len(), calls.len(), "每个调用一条结果");
    }
}
