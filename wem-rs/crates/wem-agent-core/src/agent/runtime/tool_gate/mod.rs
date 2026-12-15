//! 工具执行门 — 一次工具调用的唯一入口。
//!
//! ToolGate 是 ToolRunner 的实现：循环只经 trait 交一批调用、拿回每条一个结果，
//! 认识 AgentToolSet / Clearance / ToolContext / PermissionEngine 的只有这里。
//! 它是轮级对象——取消令牌与编辑快照点一轮一份，由起循环的地方按轮构造。
//!
//! 一次调用固定走四步，入口只有 ToolRunner::run 一个：
//!
//! 1 判定 — judge_calls + apply_pre_hooks：参数解析与语义校验 → 抽能力事实
//!   （文件路径 / 命令）→ PermissionEngine 判决 → 并入 PreToolUse 钩子的结论。
//!   放行时由权限引擎签发 Clearance（放行凭据）。
//! 2 调度 — run_parallel + run_asking：一批调用全部进并行池（上限
//!   MAX_TOOL_CONCURRENCY），只有同批内声明同一路径的那些按声明顺序串行；
//!   要用户点头的走审批通道（窗口 120s，取消 / 超时 / 断线一律按拒绝）。
//! 3 执行 — run_cleared：唯一调用工具本体的地方——panic 隔离、PostToolUse 钩子、
//!   超大结果落盘、界面摘要都在这里收口。
//! 4 审计 — record_audits：每个调用一条结构化日志（工具、来源 agent、放没放行、
//!   耗时、本次声明触碰的路径与命令）。落点是日志而不是事件流：客户端界面不需要
//!   它，线上形状因此不动。
//!
//! 不变量：执行必须先拿到 Clearance。它是执行上下文（ToolContext）的构造前提，
//! 而 Clearance 的构造函数只在权限域里可见——绕过本模块跑工具，编译不过。
//! 工具本体（Tool trait）只在 crate 内可见：crate 外拿到的只是注册表与规格，
//! 连调 execute 的名字都没有；crate 内靠 Clearance 兜。行为面由 tests 的
//! denied_calls_never_reach_the_tool_body 钉住。
//!
//! 名字纠错（别名、编辑距离、最近邻建议）在业务侧（wem-agent 的 tools::hint）：
//! 内核只报「工具名不存在」，不猜模型想写什么。

mod ask;
mod context;
mod judge;
mod run;
mod schedule;

pub(crate) use context::ClearedCall;
use judge::{Refusal, Scheduled};

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::Mutex;

use super::agent::RuntimeDeps;
use super::tool_batch::PendingToolCall;
use crate::agent::context::ContextManager;
use crate::agent::permission::PermissionEngine;
use crate::agent::tools::{AgentToolSet, ToolResult};

// ─── 产出与审计 ────────────────────────────────────────────────

/// 一次工具调用的完整产出：结果 + 工具给的界面摘要（随 ToolCallEnd 事件发出）
/// + 审计事实（随结构化日志发出）
pub(crate) struct ToolCallOutcome {
    pub id: String,
    pub result: ToolResult,
    pub summary: String,
    audit: CallAudit,
}

/// 一次调用的审计事实。字段按「事后要回答什么」定：谁（agent）调了什么
/// （tool + footprint）、放没放行（cleared）、花了多久（elapsed_ms）。
struct CallAudit {
    tool: String,
    /// 过了权限门。false = 被拒、工具不存在、参数无效、已取消、审批冲突
    cleared: bool,
    /// 执行耗时。没执行的调用没有耗时——「没有」不写成 0
    elapsed_ms: Option<u64>,
    /// 判定阶段抽出的资源面：写工具的 paths 就是它改的文件
    footprint: ToolFootprint,
}

/// 一次调用声明的资源面。权限判定与审计读同一份事实——门看什么，账上记什么
#[derive(Debug, Clone, Default)]
pub(super) struct ToolFootprint {
    paths: Vec<PathBuf>,
    command: Option<String>,
}

impl ToolCallOutcome {
    /// 没执行就收尾的调用：拒绝、工具不存在、参数无效、取消、审批冲突
    fn refused(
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
        .map(|entry| crate::agent::tools::args::usage_hint(entry.tool()))
}

/// 被拒绝、工具不存在、参数无效的调用各回一条结果。名字写错时只说「不存在」——
/// 纠正与建议是业务的事（wem-agent 的 tools::hint），内核不猜
fn refusal_outcomes(scheduled: &[Scheduled<'_>]) -> Vec<ToolCallOutcome> {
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
            let (result, summary) = match refusal {
                Refusal::Denied(reason) => (ToolResult::denied(reason.clone()), brief(reason, 80)),
                Refusal::Unknown(hint) => {
                    let reason = hint
                        .clone()
                        .unwrap_or_else(|| format!("没有名为 '{}' 的工具", call.name));
                    (ToolResult::denied(reason.clone()), brief(&reason, 80))
                }
                Refusal::Invalid(reason) => (ToolResult::error(reason.clone()), brief(reason, 80)),
            };
            Some(ToolCallOutcome::refused(
                call.id.clone(),
                call.name.clone(),
                footprint.clone(),
                result,
                summary,
            ))
        })
        .collect()
}

/// 取消导致没执行的调用补「已取消」。每个调用必须有配对的结果，这是协议的不变量，
/// 模型下一轮也据此知道哪些没跑。走拒绝这一档，不计入连续失败：这不是工具出错
fn fill_cancelled(tool_calls: &[PendingToolCall], results: &mut Vec<ToolCallOutcome>) {
    let done: HashSet<String> = results.iter().map(|outcome| outcome.id.clone()).collect();
    results.extend(
        tool_calls
            .iter()
            .filter(|call| !done.contains(&call.id))
            .map(|call| {
                ToolCallOutcome::refused(
                    call.id.clone(),
                    call.name.clone(),
                    ToolFootprint::default(),
                    ToolResult::denied(
                        "Cancelled: the run was aborted before this tool executed".to_string(),
                    ),
                    format!("工具 {} 已取消", call.name),
                )
            }),
    );
}

/// 一批工具调用的执行出口：权限、并发、审批、超限落盘、审计全在实现里，
/// 调用方只拿到「每条调用一个结果」
#[async_trait::async_trait]
pub(crate) trait ToolRunner: Send + Sync {
    /// 跑一批调用，交回结果——每条调用恰好一个结果，顺序按完成先后（调用方排回原序）。
    /// tool_set 是本步冻结的那一份：声明（发给模型的工具定义）与执行共用同一份，
    /// 执行侧不现查注册表——现查会把热重载后的新工具放进来，模型却没见过它的声明
    async fn run(
        &self,
        calls: &[PendingToolCall],
        scope_id: &str,
        tool_set: &AgentToolSet,
    ) -> Vec<ToolCallOutcome>;
}

/// 本轮编辑快照状态：(快照点 id, 已存文件集)；None = 本轮尚未发生编辑
pub(crate) type SnapshotTurnState = Option<(String, HashSet<PathBuf>)>;

/// 执行门：一批调用的唯一入口。轮级对象——取消令牌与编辑快照点一轮一份，
/// 起循环的地方按轮构造
pub(crate) struct ToolGate {
    /// 与循环同源的共享依赖（工具箱 / 历史 / 执行服务 / hooks / 事件出口）
    deps: RuntimeDeps,
    /// 运行时状态（工作目录、会话令牌、审批挂起槽）
    runtime: Arc<Mutex<crate::agent::runtime::AgentRuntime>>,
    /// 权限引擎（deny/ask 黑名单 + 危险路径保护；放行时签发 Clearance）
    permission: Arc<Mutex<PermissionEngine>>,
    /// 上下文管理器：执行上下文里的窗口占用从它的快照取
    context_manager: Arc<Mutex<ContextManager>>,
    /// 本轮的取消令牌：并行池与审批等待据此收尾
    cancel: tokio_util::sync::CancellationToken,
    /// 本 loop 属于哪个 agent（None = 主 agent）：执行上下文的身份与审计用它
    agent_id: Option<String>,
    /// 本轮编辑快照状态（见 SnapshotTurnState）
    snapshot_state: Arc<std::sync::Mutex<SnapshotTurnState>>,
}

impl ToolGate {
    pub(crate) fn new(
        deps: RuntimeDeps,
        runtime: Arc<Mutex<crate::agent::runtime::AgentRuntime>>,
        permission: Arc<Mutex<PermissionEngine>>,
        context_manager: Arc<Mutex<ContextManager>>,
        cancel: tokio_util::sync::CancellationToken,
        agent_id: Option<String>,
    ) -> Self {
        Self {
            deps,
            runtime,
            permission,
            context_manager,
            cancel,
            agent_id,
            snapshot_state: Arc::new(std::sync::Mutex::new(None)),
        }
    }
}

#[async_trait::async_trait]
impl ToolRunner for ToolGate {
    /// 先给每个调用出一条「能不能跑」的结论，再照着结论执行：能跑的按能否并发
    /// 分批，要问用户的依次问，被拒绝和不存在的直接回结果。工作目录从 runtime 现取
    async fn run(
        &self,
        calls: &[PendingToolCall],
        scope_id: &str,
        tool_set: &AgentToolSet,
    ) -> Vec<ToolCallOutcome> {
        let working_dir = self.deps.working_dir.clone();
        let working_dir = working_dir.as_path();
        let scheduled = self
            .schedule_calls(calls, scope_id, tool_set, working_dir)
            .await;
        self.run_scheduled(&scheduled, calls, tool_set, working_dir, scope_id)
            .await
    }
}

impl ToolGate {
    async fn run_scheduled(
        &self,
        scheduled: &[Scheduled<'_>],
        tool_calls: &[PendingToolCall],
        tool_set: &AgentToolSet,
        working_dir: &std::path::Path,
        scope_id: &str,
    ) -> Vec<ToolCallOutcome> {
        let mut results = self
            .run_parallel(scheduled, tool_set, working_dir, scope_id)
            .await;
        results.extend(refusal_outcomes(scheduled));
        self.run_asking(scheduled, tool_set, working_dir, scope_id, &mut results)
            .await;
        fill_cancelled(tool_calls, &mut results);
        self.record_audits(&results);
        results
    }

    /// 第四步：每个调用一条结构化记录。进日志不进事件流——审计是运维与复盘
    /// 用的，客户端界面不需要它，线上形状也就不动
    fn record_audits(&self, results: &[ToolCallOutcome]) {
        let agent = self.agent_name();
        for outcome in results {
            let audit = &outcome.audit;
            tracing::info!(
                tool = %audit.tool,
                agent = %agent,
                cleared = audit.cleared,
                elapsed_ms = ?audit.elapsed_ms,
                paths = ?audit.footprint.paths,
                command = ?audit.footprint.command,
                outcome = ?outcome.result.outcome,
                "tool call"
            );
        }
    }
    /// 钩子集合热重载：调用前克隆当前快照。clone-on-read 是有意设计——
    /// 收尾的 Post 判定用同一份 hook 集合（中途 reload 不影响进行中的工具），
    /// 且 std RwLock guard 不能跨 await
    fn hooks_snapshot(&self) -> crate::agent::hook::HookEngine {
        self.deps.globals.hooks()
    }

    /// 这次执行属于哪个 agent（主 agent 恒 main）
    fn agent_name(&self) -> String {
        self.agent_id.clone().unwrap_or_else(|| "main".to_string())
    }
}

// ─── 审批窗口 ──────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::agent::tools::ToolContext;

    use crate::agent::context::{ContextPolicy, ContextProjector};
    use crate::agent::events::event_stream::AgentEventStream;
    use crate::agent::permission::engine::RuleSet;
    use crate::agent::permission::{Behavior, PermissionEngine, RuleValue};
    use crate::agent::runtime::{AgentRuntime, ExecutionResources, RuntimeDeps};
    use crate::agent::tools::registry::ToolHandler;
    use crate::agent::tools::tool_stats::AgentStats;
    use crate::agent::tools::{
        FsTool, HistoryQuery, HistorySearchHit, Outcome, ShellTool, Tool, ToolRegistry,
    };

    use crate::tests::NoCompaction;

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
        ) -> Vec<PathBuf> {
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

    struct NoHistory;

    impl crate::agent::tools::HistoryQuerySource for NoHistory {
        fn search(&self, _query: HistoryQuery) -> Result<Vec<HistorySearchHit>, String> {
            Ok(Vec::new())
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

    /// 最小执行门夹具：deps 全用空实现，只有工具箱与权限引擎由用例给。
    /// 不真起 provider / 执行服务——run 用不到它们。交回的会话 id 本用例独一份：
    /// 工具产物落在它的会话目录下，用例拿它喂 run
    async fn gate_fixture(
        registry: Arc<ToolRegistry>,
        engine: PermissionEngine,
        working_dir: &std::path::Path,
    ) -> (ToolGate, AgentToolSet, String) {
        crate::tests::init_test_data_root();
        let session = crate::tests::unique_scope_id("gate");
        let deps = RuntimeDeps {
            router: Arc::new(crate::tests::TestRouter::empty()),
            compact_provider: None,
            working_dir: working_dir.to_path_buf(),
            budget_tokens: None,
            allowed_tools: Vec::new(),
            system_prompt_override: None,
            tools: registry.clone(),
            globals: Arc::new(crate::tests::TestGlobals::new()),
            execution: Arc::new(ExecutionResources::new_for_test()),
            artifact_store: Arc::new(crate::tests::TestArtifactStore),
            edit_snapshots: Arc::new(crate::tests::TestEditSnapshots),
            stats: Arc::new(AgentStats::new()),
            compaction: Arc::new(crate::agent::context::compaction::ThresholdStrategy),
            sink: Arc::new(AgentEventStream::new(session.clone(), "main")),
            projector: Arc::new(ContextProjector),
            transform: Arc::new(NoCompaction),
            surface: Arc::new(crate::tests::AllToolsSurface),
            prompt: Arc::new(crate::tests::TestPrompt::default()),
            probe: Arc::new(crate::tests::TestProbe),
            sensitive_files: Vec::new(),
            persist_fn: Arc::new(|_| Ok(())),
            input_persist_fn: Arc::new(|_| Ok(())),
            history: Arc::new(NoHistory),
        };
        let mut runtime = AgentRuntime::new(crate::agent::runtime::AgentRuntimeInit {
            kind: crate::agent::AgentKind::Main,
            id: "main".to_string(),
            parent: None,
            context_policy: None,
            window: None,
            permission: None,
            global_policy: ContextPolicy::default(),
            initial_context: Vec::new(),
            scope_cancel: tokio_util::sync::CancellationToken::new(),
            deps: deps.clone(),
        });
        runtime.permission = Arc::new(Mutex::new(engine));
        let runtime = Arc::new(Mutex::new(runtime));
        let (cancel, context_manager, permission) = {
            let rt = runtime.lock().await;
            (
                rt.cancel.clone(),
                rt.context_manager.clone(),
                rt.permission.clone(),
            )
        };
        let gate = ToolGate::new(deps, runtime, permission, context_manager, cancel, None);
        let tool_set = AgentToolSet::resolve(&registry, &registry.all_names(), "", 0);
        (gate, tool_set, session)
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
        let outcomes = gate.run(&calls, &session, &tool_set).await;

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

        let outcomes = gate.run(&calls, &session, &tool_set).await;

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
        let outcomes = gate.run(&calls, &session, &tool_set).await;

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

    /// 未知工具的说明由业务给：给了就用它的措辞，没给才落回「没有名为 X 的工具」
    #[tokio::test]
    async fn unknown_tool_uses_the_business_hint_when_provided() {
        let call = pending("call-miss", "read_fil");
        let with_hint = [Scheduled::Refused {
            call: &call,
            refusal: Refusal::Unknown(Some(
                "不认识工具 'read_fil'。你是不是想用 'read_file'？".to_string(),
            )),
            footprint: ToolFootprint::default(),
        }];
        let outcomes = refusal_outcomes(&with_hint);
        assert_eq!(
            outcomes[0].result.content,
            "不认识工具 'read_fil'。你是不是想用 'read_file'？"
        );

        let without_hint = [Scheduled::Refused {
            call: &call,
            refusal: Refusal::Unknown(None),
            footprint: ToolFootprint::default(),
        }];
        let outcomes = refusal_outcomes(&without_hint);
        assert_eq!(outcomes[0].result.content, "没有名为 'read_fil' 的工具");
    }
}
