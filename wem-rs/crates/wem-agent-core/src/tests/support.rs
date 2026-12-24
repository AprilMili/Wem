//! 内核测试共用设施（仅测试编译）
//!
//! 最小 ToolContext 的构造只此一份——各工具测试不必各自复制，
//! 复制出来的会随 ToolContext 字段演进各自腐烂。

use std::sync::Arc;

use crate::model::vocabulary::{ModelMessage, Usage};
use crate::model::{
    GenerationEvent, GenerationEventStream, GenerationStream, ModelApi, ModelApiError, ToolDef,
};
use futures::stream;

use crate::agent::runtime::component_set::{self, ComponentSet};
use crate::agent::runtime::profile::{AgentProfile, DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS};
use crate::agent::runtime::{
    AgentRuntime, ContextManager, ContextManagerConfig, Prompt, PromptText, UserContext,
};
use crate::agent::tools::tool_context::ToolContext;

// ─── 最小运行时 ────────────────────────────────────────────────

/// 最小 runtime：组件集按用例给，出生档案除 id 与工作目录外全默认，作用域键每份
/// 独一份——工具产物与后台输出按它落目录，固定名字会让并行用例互相覆盖。
/// 取件、占位这类用例只碰运行时自己的状态，不必真起 provider / 工具安装 / 执行服务
pub(crate) fn test_runtime(
    components: ComponentSet,
    working_dir: &std::path::Path,
) -> AgentRuntime {
    test_runtime_in_scope(components, working_dir, &unique_scope_id("test"))
}

/// 同 test_runtime，作用域键由用例给：要断言「键从档案到收尾」的用例得认得它
pub(crate) fn test_runtime_in_scope(
    components: ComponentSet,
    working_dir: &std::path::Path,
    scope_id: &str,
) -> AgentRuntime {
    AgentRuntime::new(
        AgentProfile {
            id: "main".to_string(),
            agent_id: None,
            scope_id: scope_id.to_string(),
            working_dir: working_dir.to_path_buf(),
            budget_tokens: None,
            context_max_tokens: None,
            allowed_tools: None,
            denied_tools: Vec::new(),
            system_prompt_override: None,
            tool_schema_budget_tokens: DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS,
            user_context: UserContext::default(),
            initial_context: Vec::new(),
            scope_cancel: tokio_util::sync::CancellationToken::new(),
        },
        component_set::handle(components),
    )
}

// ─── 入站来源替身 ──────────────────────────────────────────────

/// 一条测试排队输入：给定优先级与种类名（内核不解释种类，只按它出线）
pub(crate) fn test_queued(
    message: crate::agent::message::AgentMessage,
    priority: u8,
    kind: &str,
) -> crate::agent::inbox::QueuedInput {
    crate::agent::inbox::QueuedInput {
        message,
        priority,
        timing: crate::agent::inbox::DeliveryTiming::NextStep,
        origin: crate::agent::inbox::InputOrigin {
            kind: kind.to_string(),
            id: None,
            display_name: None,
        },
    }
}

/// 记录出口替身：内核测试不落盘——带消息回交的事实报「没落盘」，
/// 通知、入队账、销账、终态直接放行（这些测试不开写路径）
pub(crate) struct NoopRecorder;

#[async_trait::async_trait]
impl crate::agent::runtime::RunRecorder for NoopRecorder {
    fn enqueued(
        &self,
        _: &str,
        _: &crate::agent::inbox::QueuedInput,
    ) -> Result<(), crate::agent::runtime::RecorderError> {
        Ok(())
    }

    // 三个带消息回交的事实：返回一条空 assistant 消息，让循环的记账路径
    // 照常走完（测试断言事件序列与状态，不关消息内容）
    async fn model_output(
        &self,
        _: &crate::agent::runtime::ModelOutputFact,
    ) -> Result<crate::agent::message::AgentMessage, crate::agent::runtime::RecorderError> {
        Ok(crate::agent::message::AgentMessage::assistant_blocks(
            Vec::new(),
        ))
    }

    async fn interrupted_output(
        &self,
        _: String,
        _: String,
    ) -> Result<crate::agent::message::AgentMessage, crate::agent::runtime::RecorderError> {
        Ok(crate::agent::message::AgentMessage::assistant_blocks(
            Vec::new(),
        ))
    }

    async fn tool_results(
        &self,
        _: &[crate::agent::runtime::ToolResultFact],
    ) -> Result<crate::agent::message::AgentMessage, crate::agent::runtime::RecorderError> {
        Ok(crate::agent::message::AgentMessage::assistant_blocks(
            Vec::new(),
        ))
    }

    async fn claimed_inputs(
        &self,
        _: &[crate::agent::inbox::PendingMessage],
    ) -> Result<Vec<crate::agent::message::AgentMessage>, crate::agent::runtime::RecorderError>
    {
        Ok(Vec::new())
    }

    async fn notice(
        &self,
        _: crate::agent::message::AgentMessage,
    ) -> Result<(), crate::agent::runtime::RecorderError> {
        Ok(())
    }

    async fn run_ended(
        &self,
        _: crate::agent::runtime::RunEnded,
    ) -> Result<(), crate::agent::runtime::RecorderError> {
        Ok(())
    }

    async fn boundary(
        &self,
        _: crate::agent::runtime::RecorderBoundary,
    ) -> Result<(), crate::agent::runtime::RecorderError> {
        Ok(())
    }
}

// ─── 数据根隔离 ──────────────────────────────────────────────

/// 本进程的 WEM_DATA_ROOT 与家目录（USERPROFILE / HOME）指到同一个独占临时目录：
/// 测试不再读写真实的开发数据根（exe 往上找 .git 得到的那份 .wem_develop——
/// 开发者的会话、tui-state.json 都在里面），也不在真实家目录里建 ~/.wem。
///
/// 家目录必须一起搬：WEM_DATA_ROOT 管不到它，assistant_working_dir()（全局助手的
/// 工作区）与全局权限配置直接读家目录，漏一个就写进用户家里。
///
/// 触碰数据根之前必须调用：环境变量是进程级的，晚一步就已经写进去了，而
/// 已经建好的目录没法事后收回。目录刻意留到进程退出后不删——Rust 的静态量
/// 在进程退出时不跑析构，能覆盖「整个测试进程生命周期」的只有不删。
pub(crate) fn init_test_data_root() {
    static DATA_ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DATA_ROOT.get_or_init(|| {
        // 名字带 wem-test- 前缀：跑完留在系统临时目录里的垃圾一眼能认出来源
        let dir = tempfile::Builder::new()
            .prefix("wem-test-")
            .tempdir()
            .expect("系统临时目录不可用，测试无法隔离数据根");
        // SAFETY: 只在第一次进入时写一次，此后不再修改；进程内并发读安全
        unsafe {
            std::env::set_var("WEM_DATA_ROOT", dir.path());
            // ~ 只认这两个变量（Windows 优先 USERPROFILE），家目录跟着搬
            std::env::set_var("USERPROFILE", dir.path());
            std::env::set_var("HOME", dir.path());
        }
        dir
    });
}

/// 每份测试现场独一份的作用域 id。后台输出、工具产物、文件追踪都落在 sessions/<id>/
/// 下：固定名字会让并行用例互相删文件——收尾的 remove_dir_all 删掉了别的用例
/// 正在写的后台输出（实拍 shell_exec 的输出用例满载必红）。label 只为人读
pub(crate) fn unique_scope_id(label: &str) -> String {
    format!("{label}-{}", uuid::Uuid::new_v4().simple())
}

// ─── 工具箱 ──────────────────────────────────────────────────

/// 装一个假的 MCP 来源（一个 operation）。可选来源的用例靠它：内核自带的
/// 来源全是核心能力，可选来源只剩 MCP 这一种，没有内置的可选来源可借。
pub(crate) fn install_optional_source(
    reg: &crate::agent::tools::tool_registry::ToolRegistry,
    server: &str,
    operation: &str,
) {
    struct Probe(String);

    #[async_trait::async_trait]
    impl crate::agent::tools::interface::Tool for Probe {
        fn name(&self) -> &str {
            &self.0
        }
        fn description(&self) -> &str {
            "probe operation of a fake optional source"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }
        fn summary(
            &self,
            _: &serde_json::Value,
            _: &crate::agent::tools::result::ToolResult,
        ) -> String {
            "probe".into()
        }
        async fn execute(
            &self,
            _: serde_json::Value,
            _: &ToolContext,
        ) -> crate::agent::tools::result::ToolResult {
            crate::agent::tools::result::ToolResult::ok("ok")
        }
    }

    reg.replace_mcp_tools(
        server,
        vec![Arc::new(Probe(operation.to_string()))],
        vec![None],
    )
    // 名字由调用方给、注册表里不会撞上别的来源的名字，注册不会失败
    .expect("fake MCP source registers");
}

// ─── 脚本化假模型 ──────────────────────────────────────────────

/// 按脚本吐流的假模型：一次 stream_generation 弹一份现成的流，脚本耗尽后
/// 安静收尾（模型不再说话、不再调工具）
pub(crate) struct ScriptedProvider {
    streams:
        std::sync::Mutex<std::collections::VecDeque<Result<GenerationEventStream, ModelApiError>>>,
}

impl ScriptedProvider {
    pub(crate) fn new(script: Vec<Result<GenerationEventStream, ModelApiError>>) -> Self {
        Self {
            streams: std::sync::Mutex::new(script.into()),
        }
    }
}

#[async_trait::async_trait]
impl ModelApi for ScriptedProvider {
    async fn stream_generation(
        &self,
        _system: &str,
        _messages: &[ModelMessage],
        _tools: &[ToolDef],
    ) -> Result<GenerationStream, ModelApiError> {
        self.streams
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pop_front()
            .unwrap_or_else(|| Ok(quiet_stream()))
            .map(GenerationStream::new)
    }

    async fn complete_generation(
        &self,
        _system: &str,
        _messages: &[ModelMessage],
        _tools: &[ToolDef],
    ) -> Result<String, ModelApiError> {
        Err(ModelApiError::StreamParse(
            "脚本化假模型不产出摘要".to_string(),
        ))
    }
}

/// 一段思考 + 一段正文 + Done
pub(crate) fn reply_stream(
    thinking: &str,
    text: &str,
) -> Result<GenerationEventStream, ModelApiError> {
    Ok(Box::pin(stream::iter(vec![
        Ok(GenerationEvent::ThinkingDelta {
            text: thinking.to_string(),
        }),
        Ok(GenerationEvent::TextDelta {
            text: text.to_string(),
        }),
        Ok(done_event()),
    ])))
}

/// 一次工具调用（Begin/Delta/End）+ Done
pub(crate) fn call_stream(
    name: &str,
    args_json: &str,
) -> Result<GenerationEventStream, ModelApiError> {
    Ok(Box::pin(stream::iter(vec![
        Ok(GenerationEvent::ToolCallBegin {
            id: "call-1".to_string(),
            name: name.to_string(),
        }),
        Ok(GenerationEvent::ToolCallDelta {
            id: "call-1".to_string(),
            args_json: args_json.to_string(),
        }),
        Ok(GenerationEvent::ToolCallEnd { id: String::new() }),
        Ok(done_event()),
    ])))
}

fn done_event() -> GenerationEvent {
    GenerationEvent::Done {
        usage: Usage {
            input_tokens: 10,
            output_tokens: 5,
            ..Default::default()
        },
    }
}

fn quiet_stream() -> GenerationEventStream {
    Box::pin(stream::iter(vec![Ok(done_event())]))
}

// ─── 上下文管理器替身 ────────────────────────────────────────
//
// 循环与执行门的测试关心事件顺序、工具执行与取消，不关心装配：消息照记，
// 组装回一份空 system 的上下文，压缩触发点照叫、什么都不做

pub(crate) struct TestContextManager {
    messages: std::sync::Mutex<Vec<crate::agent::message::AgentMessage>>,
    /// 额度：随组装请求或 set_budget 进来，报告的分母从它来
    last_budget_tokens: std::sync::atomic::AtomicU32,
    /// 组装必定交回这句 Err（None = 正常组装）：替「装不下、不许发送」那条业务回报
    assemble_failure: Option<String>,
}

impl TestContextManager {
    /// 空工具面的上下文：替身不装配，条目就是账上的消息
    fn context_of_messages(&self) -> crate::agent::runtime::ModelContext {
        crate::agent::runtime::ModelContext {
            system: String::new(),
            tool_set: crate::agent::tools::AgentToolSet::empty(),
            entries: self
                .messages
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .cloned()
                .map(crate::agent::runtime::ContextEntry::Message)
                .collect(),
        }
    }

    /// 报告按真实的口径拼：替身不估 token，分类全 0，只有额度与步数是真的
    fn describe(
        &self,
        step: Option<u64>,
        context: &crate::agent::runtime::ModelContext,
    ) -> crate::agent::runtime::ContextReport {
        let usage = crate::agent::runtime::UsageSamples {
            max: self
                .last_budget_tokens
                .load(std::sync::atomic::Ordering::Relaxed),
            ..Default::default()
        };
        crate::agent::runtime::ContextReport::describe(crate::agent::runtime::ReportInput {
            step,
            usage: &usage,
            context,
            system_source: crate::agent::runtime::SystemSource::Default,
            history: crate::agent::runtime::CompactionHistory::default(),
            summary_covered: None,
            warnings: Vec::new(),
        })
    }
}

#[async_trait::async_trait]
impl ContextManager for TestContextManager {
    async fn append(&self, messages: Vec<crate::agent::message::AgentMessage>) {
        self.messages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .extend(messages);
    }

    async fn replace_all(&self, messages: Vec<crate::agent::message::AgentMessage>) {
        *self.messages.lock().unwrap_or_else(|e| e.into_inner()) = messages;
    }

    async fn messages(&self) -> Vec<crate::agent::message::AgentMessage> {
        self.messages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    async fn tagged(
        &self,
        kind: Option<&str>,
        key: Option<&str>,
    ) -> Vec<crate::agent::runtime::TaggedMessage> {
        crate::agent::runtime::collect_tagged(
            &self.messages.lock().unwrap_or_else(|e| e.into_inner()),
            kind,
            key,
        )
    }

    async fn clear(&self) {
        self.messages
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
    }

    async fn assemble(
        &self,
        req: crate::agent::runtime::AssembleRequest,
        mode: crate::agent::runtime::AssemblyMode,
    ) -> Result<crate::agent::runtime::Assembled, String> {
        if let Some(message) = &self.assemble_failure {
            return Err(message.clone());
        }
        self.last_budget_tokens.store(
            req.context_budget_tokens,
            std::sync::atomic::Ordering::Relaxed,
        );
        // 与生产的管理器同一条路：工具表是循环算好随请求进来的，这里原样冻结进产物
        let tool_set = (*req.tools).clone();
        let context = crate::agent::runtime::ModelContext {
            system: String::new(),
            tool_set,
            entries: self.context_of_messages().entries,
        };
        let is_step = matches!(mode, crate::agent::runtime::AssemblyMode::Step { .. });
        let step = is_step.then_some(req.step);
        let report = self.describe(step, &context);
        Ok(crate::agent::runtime::Assembled {
            context: is_step.then_some(context),
            report,
        })
    }

    async fn compact(
        &self,
        mode: crate::agent::runtime::CompactMode,
        _: Arc<dyn crate::model::ModelApi>,
    ) -> Result<bool, String> {
        match mode {
            crate::agent::runtime::CompactMode::Immediate => Err("测试替身不产出摘要".into()),
            crate::agent::runtime::CompactMode::Background
            | crate::agent::runtime::CompactMode::Recover => Ok(false),
        }
    }

    async fn reconfigure(&self, _: ContextManagerConfig) {}

    async fn set_budget(&self, context_budget_tokens: u32) {
        self.last_budget_tokens
            .store(context_budget_tokens, std::sync::atomic::Ordering::Relaxed);
    }

    async fn report(&self) -> crate::agent::runtime::ContextReport {
        self.describe(None, &self.context_of_messages())
    }

    async fn record_usage(&self, _: crate::model::vocabulary::Usage) {}
}

/// 上下文管理器出生工厂的替身：按出生输入造一个替身
pub(crate) struct TestContextFactory;

impl crate::agent::runtime::ContextManagerFactory for TestContextFactory {
    fn create(
        &self,
        init: crate::agent::runtime::ContextManagerInit,
        _: crate::agent::runtime::ContextShared,
    ) -> crate::agent::runtime::ContextHandle {
        Arc::new(TestContextManager {
            messages: std::sync::Mutex::new(init.initial_context),
            last_budget_tokens: std::sync::atomic::AtomicU32::new(0),
            assemble_failure: None,
        })
    }
}

/// 组装必失败的管理器工厂：`assemble` 交回用例给的那句原因
pub(crate) struct FailingAssembleFactory(pub(crate) String);

impl crate::agent::runtime::ContextManagerFactory for FailingAssembleFactory {
    fn create(
        &self,
        init: crate::agent::runtime::ContextManagerInit,
        _: crate::agent::runtime::ContextShared,
    ) -> crate::agent::runtime::ContextHandle {
        Arc::new(TestContextManager {
            messages: std::sync::Mutex::new(init.initial_context),
            last_budget_tokens: std::sync::atomic::AtomicU32::new(0),
            assemble_failure: Some(self.0.clone()),
        })
    }
}

// ─── 平台测试探针 ────────────────────────────────────────────
//
// 内核测试要看「按装配注册后的样子」：名字与别名、能力面（路径/命令事实）、
// 真执行。具体工具在 wem-agent——这里给同形的探针，断言针对平台行为。

/// 一组探针：文件读/写、搜索、shell、时间（名字与别名按装配后的样子）
pub(crate) fn probe_registry() -> crate::agent::tools::ToolRegistry {
    use crate::agent::tools::tool_source::ToolSource;
    let registry = crate::agent::tools::ToolRegistry::new();
    registry.register_fs(ProbeReadFile);
    registry.register_fs(ProbeWriteFile);
    registry.register_in(ToolSource::builtin("search"), Arc::new(ProbeGrep));
    registry.register_shell(ProbeShell);
    registry.register_in(ToolSource::builtin("system"), Arc::new(ProbeTime));
    registry
}

// ─── 文案替身 ────────────────────────────────────────────────
//
// 返回可辨认的 token。内核测试守机制（哪段进了 system、通知发没发）；
// 措辞的逐字守卫与折叠统计在业务侧（DefaultPrompt 的用例）。

#[derive(Default)]
pub(crate) struct TestPrompt;

impl TestPrompt {
    /// 折叠之后顶上的那一行：折叠与组装的用例拿它比对
    pub(crate) const REPEAT_RESULT_STUB: &'static str = "<repeat-result:见上文>";
}

impl Prompt for TestPrompt {
    fn text(&self, text: PromptText<'_>) -> String {
        match text {
            // ─── 内核时机 ────────────────────────────────────────────
            PromptText::ToolCallsIncomplete { errors } => {
                format!("<tool-calls-incomplete:{errors}>")
            }
            PromptText::CancelledToolResult => "<cancelled-tool-result>".into(),
            PromptText::StopHookBlock { reason } => format!("<stop-hook-block:{reason}>"),
            PromptText::BudgetExceeded { cap } => format!("<budget-exceeded:{cap}>"),
            PromptText::ToolsChanged { added, removed } => format!(
                "<tools-changed:+{}:-{}>{}",
                added
                    .iter()
                    .filter(|name| !removed.contains(name))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(","),
                removed
                    .iter()
                    .filter(|name| !added.contains(name))
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(","),
                {
                    let updated: Vec<&String> =
                        added.iter().filter(|name| removed.contains(name)).collect();
                    if updated.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "<updated:{}>",
                            updated
                                .iter()
                                .map(|name| name.as_str())
                                .collect::<Vec<_>>()
                                .join(",")
                        )
                    }
                }
            ),
            PromptText::UnknownTool { name, available } => {
                format!("<unknown-tool:{name}:{}>", available.join(","))
            }
            PromptText::RepeatResultStub => Self::REPEAT_RESULT_STUB.to_string(),
            PromptText::LostResultPlaceholder { tool_use_id } => {
                format!("<lost-result:{tool_use_id}>")
            }
            // ─── 装配 ────────────────────────────────────────────────
            PromptText::MainIdentity { working_dir } => {
                format!("<main-identity:{}>", working_dir.display())
            }
            PromptText::SubAgentIdentity {
                parent,
                task_summary,
            } => {
                format!("<sub-agent-identity:{parent}:{task_summary}>")
            }
            PromptText::CopyIdentity {
                origin,
                task_summary,
            } => {
                format!("<copy-identity:{origin}:{task_summary}>")
            }
            PromptText::Rules => "<rules>".into(),
            PromptText::OverrideRules => "<override-rules>".into(),
            PromptText::Safety => "<safety>".into(),
            PromptText::ToolsSection { guides } => format!(
                "<tools-section:{}>",
                guides
                    .iter()
                    .map(|(name, _)| *name)
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            PromptText::FolderDoc { entries, truncated } => {
                format!("<folder-doc:{}:{truncated}>", entries.len())
            }
            PromptText::EnvironmentBlock { snapshot } => {
                format!("<environment-block:{}>", snapshot.working_dir)
            }
            PromptText::EnvironmentUpdate { snapshot } => {
                format!("<environment-update:{}>", snapshot.working_dir)
            }
            PromptText::NoVisionSupport => "<no-vision-support>".into(),
            PromptText::ImageOmittedTooMany => "<image-omitted-too-many>".into(),
            PromptText::CompactStalled => "<compact-stalled>".into(),
            PromptText::SourcesDeferred { sources } => {
                format!("<sources-deferred:{}>", sources.join(","))
            }
            PromptText::ContextOverflow { overflow } => format!(
                "<context-overflow:{}/{}>",
                overflow.used_tokens, overflow.budget_tokens
            ),
            PromptText::FoldDigest { digest } => {
                format!("<fold-digest:{}>", digest.dropped_results)
            }
            PromptText::SummaryRequest => "<summary-request>".into(),
            PromptText::SummaryRecentFiles { files } => {
                format!("<summary-recent-files:{}>", files.join(","))
            }
            PromptText::EarlierSummary { summary } => format!("<earlier-summary:{summary}>"),
            PromptText::ReportChannelName => "<report-channel>".into(),
            // ─── 通知与拒绝 ──────────────────────────────────────────
            PromptText::FileNotRead => "<file-not-read>".into(),
            PromptText::FileModifiedSinceRead => "<file-modified-since-read>".into(),
            PromptText::FileRangeUnseen { ranges } => format!(
                "<file-range-unseen:{}>",
                ranges
                    .iter()
                    .map(|(start, end)| format!("{start}-{end}"))
                    .collect::<Vec<_>>()
                    .join(",")
            ),
            PromptText::SubAgentState { state } => format!("<sub-agent-state:{state:?}>"),
            PromptText::TaskInterruption { running } => {
                format!("<task-interruption:{}>", running.len())
            }
            PromptText::TaskProgress { elapsed, tail } => {
                format!("<task-progress:{elapsed}:{tail}>")
            }
            PromptText::TaskAttention { elapsed, tail } => {
                format!("<task-attention:{elapsed}:{tail}>")
            }
            PromptText::TaskTimedOut { summary } => format!("<task-timed-out:{summary}>"),
        }
    }
}

fn probe_path(
    args: &serde_json::Value,
    working_dir: &std::path::Path,
) -> Option<std::path::PathBuf> {
    args.get("path")
        .and_then(|v| v.as_str())
        .map(|path| working_dir.join(path))
}

/// read_file 的规范形状是 files 数组（平台的参数归一按这个名字搬 path）
fn probe_read_paths(
    args: &serde_json::Value,
    working_dir: &std::path::Path,
) -> Vec<std::path::PathBuf> {
    args.get("files")
        .and_then(|v| v.as_array())
        .map(|files| {
            files
                .iter()
                .filter_map(|entry| entry.get("path").and_then(|v| v.as_str()))
                .map(|path| working_dir.join(path))
                .collect()
        })
        // 探针：参数里没有 files 列表就没有要读的路径
        .unwrap_or_default()
}

struct ProbeReadFile;

#[async_trait::async_trait]
impl crate::agent::tools::Tool for ProbeReadFile {
    fn name(&self) -> &str {
        "read_file"
    }
    /// 探针照着生产 read_file 的声明：结果只由输入决定，可折叠
    fn repeat_safe(&self) -> bool {
        true
    }
    fn description(&self) -> &str {
        "探针：读一个文件"
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {"files": {
            "type": "array",
            "items": {"type": "object", "properties": {"path": {"type": "string"}}},
        }}})
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["read"]
    }
    /// 探针跟着生产的 read_file 走：单数 path 搬进 files[0]
    fn normalize_input(&self, args: &mut serde_json::Value) -> Option<String> {
        let object = args.as_object_mut()?;
        if object.contains_key("files") {
            return None;
        }
        let path = object.remove("path")?;
        object.insert("files".into(), serde_json::json!([{ "path": path }]));
        Some("单数 path 已按 files[0] 处理".to_string())
    }
    fn summary(&self, _: &serde_json::Value, _: &crate::agent::tools::ToolResult) -> String {
        "read".into()
    }
    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &ToolContext,
    ) -> crate::agent::tools::ToolResult {
        let Some(path) = probe_read_paths(&args, &ctx.env.working_dir)
            .into_iter()
            .next()
        else {
            return crate::agent::tools::ToolResult::error("缺少 path");
        };
        match tokio::fs::read_to_string(&path).await {
            Ok(text) => crate::agent::tools::ToolResult::ok(text),
            Err(error) => crate::agent::tools::ToolResult::error(format!("读取失败: {error}")),
        }
    }
}

impl crate::agent::tools::FsTool for ProbeReadFile {
    fn path_targets(
        &self,
        args: &serde_json::Value,
        working_dir: &std::path::Path,
    ) -> Vec<std::path::PathBuf> {
        probe_read_paths(args, working_dir)
    }
}

struct ProbeWriteFile;

#[async_trait::async_trait]
impl crate::agent::tools::Tool for ProbeWriteFile {
    fn name(&self) -> &str {
        "write_file"
    }
    fn description(&self) -> &str {
        "探针：写一个文件"
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {
            "path": {"type": "string"},
            "content": {"type": "string"},
        }})
    }
    fn summary(&self, _: &serde_json::Value, _: &crate::agent::tools::ToolResult) -> String {
        "write".into()
    }
    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &ToolContext,
    ) -> crate::agent::tools::ToolResult {
        let Some(path) = probe_path(&args, &ctx.env.working_dir) else {
            return crate::agent::tools::ToolResult::error("缺少 path");
        };
        let content = args.get("content").and_then(|v| v.as_str()).unwrap_or("");
        match tokio::fs::write(&path, content).await {
            Ok(()) => crate::agent::tools::ToolResult::ok("written"),
            Err(error) => crate::agent::tools::ToolResult::error(format!("写入失败: {error}")),
        }
    }
}

impl crate::agent::tools::FsTool for ProbeWriteFile {
    fn path_targets(
        &self,
        args: &serde_json::Value,
        working_dir: &std::path::Path,
    ) -> Vec<std::path::PathBuf> {
        probe_path(args, working_dir).into_iter().collect()
    }
}

struct ProbeGrep;

#[async_trait::async_trait]
impl crate::agent::tools::Tool for ProbeGrep {
    fn name(&self) -> &str {
        "grep"
    }
    fn description(&self) -> &str {
        "探针：搜索"
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {"pattern": {"type": "string"}}})
    }
    fn aliases(&self) -> &'static [&'static str] {
        &["rg"]
    }
    fn summary(&self, _: &serde_json::Value, _: &crate::agent::tools::ToolResult) -> String {
        "grep".into()
    }
    async fn execute(
        &self,
        _: serde_json::Value,
        _: &ToolContext,
    ) -> crate::agent::tools::ToolResult {
        crate::agent::tools::ToolResult::ok("")
    }
}

struct ProbeShell;

#[async_trait::async_trait]
impl crate::agent::tools::Tool for ProbeShell {
    fn name(&self) -> &str {
        "shell_exec"
    }
    fn description(&self) -> &str {
        "探针：起一条命令并交回输出"
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {
            "command": {"type": "string"},
            "description": {"type": "string"},
        }})
    }
    fn summary(&self, _: &serde_json::Value, result: &crate::agent::tools::ToolResult) -> String {
        result.content.clone()
    }
    async fn execute(
        &self,
        args: serde_json::Value,
        ctx: &ToolContext,
    ) -> crate::agent::tools::ToolResult {
        let command = args.get("command").and_then(|v| v.as_str()).unwrap_or("");
        // 平台进程层（wem-agent 的 shell）不进内核：探针自己起解释器。Windows
        // 走 PowerShell（用例里的命令是 PowerShell 语法），其余走 sh
        let mut cmd = if cfg!(target_os = "windows") {
            let mut c = tokio::process::Command::new("powershell");
            c.args(["-NoProfile", "-NonInteractive", "-Command", command]);
            c
        } else {
            let mut c = tokio::process::Command::new("sh");
            c.arg("-c").arg(command);
            c
        };
        let output = cmd.current_dir(&ctx.env.working_dir).output().await;
        match output {
            Ok(output) => crate::agent::tools::ToolResult::ok(
                String::from_utf8_lossy(&output.stdout).to_string(),
            ),
            Err(error) => crate::agent::tools::ToolResult::error(format!("起进程失败: {error}")),
        }
    }
}

impl crate::agent::tools::ShellTool for ProbeShell {
    fn command_target(&self, args: &serde_json::Value) -> Option<String> {
        args.get("command")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    }
}

struct ProbeTime;

#[async_trait::async_trait]
impl crate::agent::tools::Tool for ProbeTime {
    fn name(&self) -> &str {
        "current_time"
    }
    fn description(&self) -> &str {
        "探针：报当前时间"
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object", "properties": {}})
    }
    fn summary(&self, _: &serde_json::Value, _: &crate::agent::tools::ToolResult) -> String {
        "time".into()
    }
    async fn execute(
        &self,
        _: serde_json::Value,
        _: &ToolContext,
    ) -> crate::agent::tools::ToolResult {
        crate::agent::tools::ToolResult::ok("12:00:00")
    }
}

// ─── 存储出口替身 ──────────────────────────────────────────────
//
// 落盘不在内核：测试只关心「引用能取回全文」「存不了时正文留在结果里」，
// 布局归业务实现的测试。产物写进本进程独占的临时目录——目录刻意留到进程
// 退出后不删，理由同 init_test_data_root

/// 永远存不了：守「落盘失败不把成功的工具调用变成错误」
pub(crate) struct FailingArtifactStore;

#[async_trait::async_trait]
impl crate::agent::tools::ArtifactStore for FailingArtifactStore {
    async fn put_text(
        &self,
        _: &str,
    ) -> Result<crate::model::vocabulary::ToolArtifactRef, crate::agent::tools::ArtifactError> {
        Err(std::io::Error::other("disk full").into())
    }

    async fn put_binary(
        &self,
        _: &[u8],
        _: &str,
    ) -> Result<std::path::PathBuf, crate::agent::tools::ArtifactError> {
        Err(std::io::Error::other("disk full").into())
    }

    async fn put_image(
        &self,
        _: &[u8],
        _: &str,
    ) -> Result<std::path::PathBuf, crate::agent::tools::ArtifactError> {
        Err(std::io::Error::other("disk full").into())
    }

    fn is_artifact(&self, _: &std::path::Path) -> bool {
        false
    }
}

/// 通知出口替身：记下框架交出的每条事实（哪个作业、哪种状态、什么正文）
#[derive(Clone, Default)]
pub(crate) struct RecordingNotify(
    std::sync::Arc<std::sync::Mutex<Vec<crate::agent::background::BackgroundNotice>>>,
);

impl RecordingNotify {
    pub(crate) fn notices(&self) -> Vec<crate::agent::background::BackgroundNotice> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl crate::agent::background::BackgroundNotify for RecordingNotify {
    fn notify(&self, notice: crate::agent::background::BackgroundNotice) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(notice);
    }
}

/// 测试里的模型能力：窗口按用例给的来，没给就用内核默认窗口（与
/// effective_context_budget_tokens 的 None 同口径）；其余能力测试不区分，给一份常见值
pub(crate) fn test_capabilities(
    context_window: Option<u32>,
) -> crate::model::model_capabilities::ModelCapabilities {
    crate::model::model_capabilities::ModelCapabilities {
        context_window: context_window.unwrap_or(crate::agent::runtime::DEFAULT_MAX_CONTEXT_TOKENS),
        max_output: 16_384,
        input: crate::model::model_capabilities::ModelInput {
            text: true,
            image: false,
        },
        thinking_levels: Vec::new(),
        cost: crate::model::model_capabilities::ModelCost::default(),
        tool_updates: crate::model::model_capabilities::ToolUpdateSupport::None,
    }
}

/// 模型路由替身：按名字给预先造好的协议适配器；窗口按需给。
/// 空表 = 任何路由都报「未注册」（与空注册表同义）
#[derive(Default)]
pub(crate) struct TestSelector {
    routes: std::collections::HashMap<String, Arc<dyn crate::model::ModelApi>>,
    model: String,
    window: Option<u32>,
}

impl TestSelector {
    pub(crate) fn empty() -> Self {
        Self::default()
    }

    pub(crate) fn with(model: &str, provider: Arc<dyn crate::model::ModelApi>) -> Self {
        let mut routes = std::collections::HashMap::new();
        routes.insert(model.to_string(), provider);
        Self {
            routes,
            model: model.to_string(),
            window: None,
        }
    }
}

impl crate::agent::runtime::ModelSelector for TestSelector {
    fn resolve(
        &self,
        _: &str,
    ) -> Result<crate::model::Model, crate::agent::runtime::ResolveFailure> {
        match self.routes.iter().next() {
            Some((model, provider)) => Ok(crate::model::Model {
                name: model.clone(),
                api: provider.clone(),
                capabilities: test_capabilities(self.window),
            }),
            None => Err(crate::agent::runtime::ResolveFailure {
                requested: self.model.clone(),
                capabilities: self.window.map(|window| test_capabilities(Some(window))),
                message: format!("模型 '{}' 未注册（无对应 provider 端点）", self.model),
            }),
        }
    }
}
