//! 工具域测试共用设施（仅测试编译）
//!
//! 最小 ToolContext 的构造只此一份——各工具测试不必各自复制，
//! 复制出来的会随 ToolContext 字段演进各自腐烂。

use std::sync::Arc;

use crate::model::vocabulary::{ModelMessage, Usage};
use crate::model::{
    GenerationEvent, GenerationEventStream, GenerationStream, ModelApi, ModelApiError, ToolDef,
};
use futures::stream;

use crate::agent::runtime::ContextManager;
use crate::agent::tools::context::ToolContext;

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

/// 记账替身：循环的记账点照叫，计数留给需要它的业务测试
#[derive(Default)]
pub(crate) struct NoopStats;

impl crate::agent::runtime::StatsSink for NoopStats {
    fn record_step(&self) {}
    fn record_tokens(&self, _: u64, _: u64) {}
    fn record_tools(&self, _: &[(&str, bool)]) {}
    fn record_completed(&self) {}
    fn record_error(&self) {}
    fn record_cancelled(&self) {}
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
            crate::agent::message::MessageSender::new(
                crate::agent::message::MessageSender::ASSISTANT,
            ),
            Vec::new(),
        ))
    }

    async fn interrupted_output(
        &self,
        _: String,
        _: String,
    ) -> Result<crate::agent::message::AgentMessage, crate::agent::runtime::RecorderError> {
        Ok(crate::agent::message::AgentMessage::assistant_blocks(
            crate::agent::message::MessageSender::new(
                crate::agent::message::MessageSender::ASSISTANT,
            ),
            Vec::new(),
        ))
    }

    async fn tool_results(
        &self,
        _: &[crate::agent::runtime::ToolResultFact],
    ) -> Result<crate::agent::message::AgentMessage, crate::agent::runtime::RecorderError> {
        Ok(crate::agent::message::AgentMessage::assistant_blocks(
            crate::agent::message::MessageSender::new(
                crate::agent::message::MessageSender::ASSISTANT,
            ),
            Vec::new(),
        ))
    }

    async fn claimed_inputs(
        &self,
        _: &[crate::agent::runtime::PendingMessage],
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
    reg: &crate::agent::tools::registry::ToolRegistry,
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
    state: std::sync::Mutex<TestContextState>,
}

struct TestContextState {
    messages: Vec<crate::agent::message::AgentMessage>,
    policy: crate::agent::runtime::ContextPolicy,
    context_budget_tokens: u32,
    user_context: crate::agent::runtime::UserContext,
}

#[async_trait::async_trait]
impl ContextManager for TestContextManager {
    async fn append_message(&self, message: crate::agent::message::AgentMessage) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .messages
            .push(message);
    }

    async fn set_messages(&self, messages: Vec<crate::agent::message::AgentMessage>) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .messages = messages;
    }

    async fn messages(&self) -> Vec<crate::agent::message::AgentMessage> {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .messages
            .clone()
    }

    async fn transferable_messages(&self) -> Vec<crate::agent::message::AgentMessage> {
        self.messages().await
    }

    async fn clear_conversation(&self) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .messages
            .clear();
    }

    async fn user_context(&self) -> crate::agent::runtime::UserContext {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .user_context
            .clone()
    }

    async fn set_user_context(&self, ctx: crate::agent::runtime::UserContext) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .user_context = ctx;
    }

    async fn set_agent_roster(&self, _: String) {}

    async fn policy(&self) -> crate::agent::runtime::ContextPolicy {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .policy
            .clone()
    }

    async fn policy_for(
        &self,
        override_policy: Option<&crate::agent::runtime::ContextPolicy>,
    ) -> crate::agent::runtime::ContextPolicy {
        override_policy.cloned().unwrap_or_else(|| {
            self.state
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .policy
                .clone()
        })
    }

    async fn context_budget_tokens(&self) -> u32 {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .context_budget_tokens
    }

    async fn set_context_budget_tokens(&self, next: u32) {
        self.state
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .context_budget_tokens = next;
    }

    async fn assemble(
        &self,
        req: crate::agent::runtime::AssembleRequest,
    ) -> Result<crate::agent::runtime::ModelContext, String> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let tool_set = crate::agent::tools::AgentToolSet::resolve(
            &req.tools,
            &req.tool_names,
            &req.agent_id,
            state.policy.tool_schema_budget_tokens,
        );
        Ok(crate::agent::runtime::ModelContext {
            system: String::new(),
            tool_set,
            entries: state
                .messages
                .iter()
                .cloned()
                .map(crate::agent::runtime::ContextEntry::Message)
                .collect(),
        })
    }

    async fn preview(
        &self,
        req: crate::agent::runtime::PreviewRequest,
    ) -> Result<crate::agent::runtime::ContextPreview, String> {
        let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let tool_set = crate::agent::tools::AgentToolSet::resolve(
            &req.tools,
            &req.tool_names,
            &req.agent_id,
            state.policy.tool_schema_budget_tokens,
        );
        Ok(crate::agent::runtime::ContextPreview {
            context: crate::agent::runtime::ModelContext {
                system: String::new(),
                tool_set,
                entries: state
                    .messages
                    .iter()
                    .cloned()
                    .map(crate::agent::runtime::ContextEntry::Message)
                    .collect(),
            },
            usage: crate::agent::runtime::UsageSamples::default(),
        })
    }

    async fn calibrate(&self, _: crate::model::vocabulary::Usage) {}

    async fn snapshot(&self) -> crate::agent::runtime::UsageSamples {
        crate::agent::runtime::UsageSamples {
            max: self.context_budget_tokens().await,
            ..Default::default()
        }
    }

    async fn compact(&self, _: &dyn crate::model::ModelApi) -> Result<(), String> {
        Err("测试替身不产出摘要".into())
    }

    async fn schedule_compaction(
        &self,
        _: &Option<Arc<dyn crate::model::ModelApi>>,
        _: Option<&Arc<dyn crate::model::ModelApi>>,
    ) {
    }

    async fn take_stalled_notice(&self) -> Option<String> {
        None
    }

    async fn recover_overflow(&self, _: &dyn crate::model::ModelApi) -> bool {
        false
    }
}

/// 上下文管理器出生工厂的替身：按出生输入造一个替身
pub(crate) struct TestContextFactory;

impl crate::agent::runtime::ContextManagerFactory for TestContextFactory {
    fn create(
        &self,
        init: crate::agent::runtime::ContextManagerInit,
    ) -> crate::agent::runtime::ContextHandle {
        Arc::new(TestContextManager {
            state: std::sync::Mutex::new(TestContextState {
                messages: init.initial_context,
                policy: init.policy,
                context_budget_tokens: init.context_budget_tokens,
                user_context: init.user_context,
            }),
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

/// 工具面替身：名单 = 注册表全量（平台测试只关心「名单被吸附」这件事）
pub(crate) struct AllToolsSurface;

impl crate::agent::tools::ToolSurface for AllToolsSurface {
    fn names(
        &self,
        _allowed: &[String],
        registry: &crate::agent::tools::ToolRegistry,
    ) -> Vec<String> {
        registry.all_names()
    }
}

// ─── 文案替身 ────────────────────────────────────────────────
//
// 返回可辨认的 token。内核测试守机制（哪段进了 system、通知发没发）；
// 措辞的逐字守卫与折叠统计在业务侧（DefaultPrompt 的用例）。
// trait 的方法必须全部实现是语言规定，这里一律一行 token——不是产品文案的副本

#[derive(Default)]
pub(crate) struct TestPrompt;
impl TestPrompt {
    pub(crate) fn placeholder_factory() -> impl Fn(&str) -> String {
        move |tool_use_id| Self.lost_result_placeholder(tool_use_id)
    }

    pub(crate) fn lost_result_placeholder(&self, tool_use_id: &str) -> String {
        format!("<lost-result:{tool_use_id}>")
    }
}

impl crate::agent::prompt_text::PromptText for TestPrompt {
    fn nudge_stalled(&self) -> String {
        "<nudge-stalled>".into()
    }

    fn tool_calls_incomplete(&self, errors: &str) -> String {
        format!("<tool-calls-incomplete:{errors}>")
    }

    fn cancelled_tool_result(&self) -> String {
        "<cancelled-tool-result>".into()
    }

    fn stop_hook_block(&self, reason: &str) -> String {
        format!("<stop-hook-block:{reason}>")
    }

    fn budget_exceeded(&self, cap: u64) -> String {
        format!("<budget-exceeded:{cap}>")
    }

    fn background_progress(&self, _: &str, _: &str) -> String {
        "<background-progress>".into()
    }

    fn background_silent(&self, _: &str, _: &str) -> String {
        "<background-silent>".into()
    }

    fn background_timed_out(&self, summary: &str) -> String {
        format!("<background-timed-out:{summary}>")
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

/// 写得进去的产物存储：每份一个 uuid 文件，引用带回原文字节数
pub(crate) struct TestArtifactStore;

fn artifact_dir() -> &'static std::path::Path {
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| tempfile::tempdir().expect("系统临时目录不可用"))
        .path()
}

#[async_trait::async_trait]
impl crate::agent::tools::ArtifactStore for TestArtifactStore {
    async fn put_text(
        &self,
        content: &str,
    ) -> Result<crate::model::vocabulary::ToolArtifactRef, crate::agent::tools::ArtifactError> {
        let path = artifact_dir().join(format!("{}.txt", uuid::Uuid::new_v4()));
        tokio::fs::write(&path, content).await?;
        Ok(crate::model::vocabulary::ToolArtifactRef {
            path: path.to_string_lossy().into_owned(),
            original_bytes: content.len() as u64,
        })
    }

    async fn put_binary(
        &self,
        bytes: &[u8],
        extension: &str,
    ) -> Result<std::path::PathBuf, crate::agent::tools::ArtifactError> {
        let path = artifact_dir().join(format!("{}.{extension}", uuid::Uuid::new_v4()));
        tokio::fs::write(&path, bytes).await?;
        Ok(path)
    }

    fn is_artifact(&self, path: &std::path::Path) -> bool {
        path.starts_with(artifact_dir())
    }
}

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
) -> crate::model::capabilities::ModelCapabilities {
    crate::model::capabilities::ModelCapabilities {
        context_window: context_window.unwrap_or(crate::agent::runtime::DEFAULT_MAX_CONTEXT_TOKENS),
        max_output: 16_384,
        input: crate::model::capabilities::ModelInput {
            text: true,
            image: false,
        },
        reasoning: false,
        thinking_levels: Vec::new(),
        cost: crate::model::capabilities::ModelCost::default(),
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

// ─── provider 投影用的图片 ──────────────────────────────────

/// 一张 1×1 的 png。投影函数吃真实文件路径，所以测试必须把它落盘。
const ONE_PIXEL_PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

/// 在独占的临时目录里写一张 1×1 png，返回目录与图片路径。
///
/// 调用方必须把目录绑到变量上并活到测试结尾，否则图片会在投影读取之前被删掉。
/// 用独占目录而不是固定文件名：并行跑测试时固定名字会互相覆盖，还留下永不清理的垃圾。
pub(crate) fn write_test_png(name: &str) -> (tempfile::TempDir, String) {
    use base64::Engine as _;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(ONE_PIXEL_PNG)
        // 常量是编译期固定的合法 base64，解码只可能成功
        .expect("ONE_PIXEL_PNG 不是合法 base64");
    let dir = tempfile::tempdir().expect("系统临时目录不可用，投影测试无法落盘");
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).expect("临时目录不可写，投影测试无法落盘");
    let shown = path.to_string_lossy().into_owned();
    (dir, shown)
}
