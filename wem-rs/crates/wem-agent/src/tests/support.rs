//! 会话层测试共用设施（仅测试编译）
//!
//! 工具夹具（最小 ToolContext、假 MCP 来源）随具体工具一起来到会话层；
//! 内核的测试替身（ScriptedProvider、NoCompaction）留在 wem-agent-core。
//! 要落盘的用例各建自己的 TempDir 当数据根：没有进程级的数据根，也不改环境变量

use std::path::Path;
use std::sync::Arc;

use wem_agent_core::agent::runtime::TaggedMessage;
use wem_agent_core::agent::tools::question::{Question, QuestionReply, QuestionResolution};
use wem_agent_core::agent::tools::{
    AskSink, ContextFacts, Tool, ToolContext, ToolEnv, ToolIdent, ToolRegistry, ToolResources,
    ToolResult,
};

use crate::agent::catalog::snapshot::CatalogSnapshot;
use crate::agent::catalog::{Catalog, EndpointInfo};
use crate::agent::context::EnvironmentProbe;
use crate::agent::process::{ProcessExecutor, ShellBackend};
use crate::agent::sessions::SessionRegistry;
use crate::agent::sessions::notice_bus::NoticeBus;
use crate::agent::sessions::settings::SessionSettings;
use crate::agent::tools::ToolCapabilities;
use wem_agent_core::agent::background::BackgroundRegistry;
use wem_agent_core::agent::runtime::{Prompt, PromptText};
use wem_agent_core::model::vocabulary::{ModelMessage, Usage};
use wem_agent_core::model::{GenerationEvent, GenerationStream, ModelApi, ModelApiError, ToolDef};
use wem_provider::EndpointConfig;
use wem_provider::ModelApiKind;

// ─── 会话表 ──────────────────────────────────────────────────

/// 无库的会话表，数据根与全局助手工作区落在独占的临时目录里。
/// 目录本体随返回值交回：必须绑到变量上活到用例结尾——会话还在往里落盘时
/// 目录没了，写进去的东西就没人收
pub(crate) fn registry_in_temp_dir() -> (SessionRegistry, tempfile::TempDir) {
    let data_root = tempfile::tempdir().expect("系统临时目录不可用");
    let registry = SessionRegistry::new(data_root.path(), &data_root.path().join("assistant"));
    (registry, data_root)
}

/// 带内存库的会话表：卸载之后要能从库重建的用例用它。目录本体的约定同上
pub(crate) fn registry_with_db(settings: SessionSettings) -> (SessionRegistry, tempfile::TempDir) {
    let data_root = tempfile::tempdir().expect("系统临时目录不可用");
    let registry = SessionRegistry::with_db(
        crate::repo::init_memory_db(),
        CatalogSnapshot::default(),
        settings,
        crate::agent::tools::ToolRegistry::new(),
        data_root.path(),
        &data_root.path().join("assistant"),
    );
    (registry, data_root)
}

/// 无库、带一个解得出的默认模型（mock-1）的会话表：要在会话里派发子 agent 的用例用它——
/// 子 agent 是按需出生，出生检查把「模型解不出来」当 Error 拒。约定同 registry_in_temp_dir
pub(crate) fn registry_with_model() -> (SessionRegistry, tempfile::TempDir) {
    let data_root = tempfile::tempdir().expect("系统临时目录不可用");
    // 模型由假模型应答：这张表里派出的子 agent 会真起一轮，不碰网络
    let catalog = Catalog::from_endpoints_with(
        vec![(
            EndpointConfig {
                // 图片降级文案与 daemon 装配同一句：真模型接口投影图片时要它
                no_vision_text: Some(
                    crate::agent::prompt::DefaultPrompt.text(PromptText::NoVisionSupport),
                ),
                ..EndpointConfig::default()
            },
            EndpointInfo::new("mock", "http://localhost", ModelApiKind::Chat)
                .key("k".into())
                .model("mock-1", 200_000, 8_192),
        )],
        Arc::new(|_, _: &EndpointConfig| Arc::new(OneLineText) as Arc<dyn ModelApi>),
    )
    .expect("测试目录应能建出来");
    let registry = SessionRegistry::with_catalog(
        CatalogSnapshot {
            catalog,
            ..CatalogSnapshot::default()
        },
        data_root.path(),
        &data_root.path().join("assistant"),
    );
    (registry, data_root)
}

/// 一句文本就收尾的假模型：带模型的会话表里派出的子 agent 起的那一轮由它应答
struct OneLineText;

#[async_trait::async_trait]
impl ModelApi for OneLineText {
    async fn stream_generation(
        &self,
        _system: &str,
        _messages: &[ModelMessage],
        _tools: &[ToolDef],
    ) -> Result<GenerationStream, ModelApiError> {
        let events = vec![
            Ok(GenerationEvent::TextDelta {
                text: "ok".to_string(),
            }),
            Ok(GenerationEvent::Done {
                usage: Usage::default(),
            }),
        ];
        Ok(GenerationStream::new(Box::pin(futures::stream::iter(
            events,
        ))))
    }

    async fn complete_generation(
        &self,
        _system: &str,
        _messages: &[ModelMessage],
        _tools: &[ToolDef],
    ) -> Result<String, ModelApiError> {
        Ok(String::new())
    }
}

/// 每份测试现场独一份的会话 id。后台输出、工具产物、文件追踪都落在 sessions/<id>/
/// 下：固定名字会让并行用例互相删文件——收尾的 remove_dir_all 删掉了别的用例
/// 正在写的后台输出（实拍 shell_exec 的输出用例满载必红）。label 只为人读
pub(crate) fn unique_session_id(label: &str) -> String {
    format!("{label}-{}", uuid::Uuid::new_v4().simple())
}

// ─── 上下文与工具 ────────────────────────────────────────────

/// 环境探针替身：不起进程、不碰文件——仓库根就是目录自己，无 git。
/// 上下文域的用例（装配、压缩、计量）只关心装配链路本身，不关心本机的
/// git 事实
#[derive(Clone, Copy, Default)]
pub(crate) struct TestProbe;

impl EnvironmentProbe for TestProbe {
    fn repo_root(&self, dir: &std::path::Path) -> std::path::PathBuf {
        dir.to_path_buf()
    }

    fn folder_name(&self, dir: &std::path::Path) -> String {
        dir.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            // 探针：根目录没有名字，空串即「没有」
            .unwrap_or_default()
    }

    fn git_status(&self, _: &std::path::Path) -> (Option<String>, u32) {
        (None, 0)
    }

    /// 测试替身不认识产品文件名：给空清单，说明书加载按「没有」处理
    fn doc_names(&self) -> Vec<String> {
        Vec::new()
    }
}

/// 装配后的内置注册表：重复结果折叠与预览的用例用真实 read_file
///（声明 repeat_safe，折叠的判据跟着生产的声明走）
pub(crate) fn probe_registry() -> ToolRegistry {
    crate::agent::tools::builtin_registry(Arc::new(crate::agent::prompt::DefaultPrompt))
}

/// 把一组账上事实装进上下文的快照：模拟「这些消息已在有效上下文里」，
/// 编辑守卫的用例靠它把 read_file 刚贴的标签交给下一次调用
pub(crate) fn with_facts(ctx: ToolContext, facts: Vec<TaggedMessage>) -> ToolContext {
    ToolContext {
        context: ContextFacts::new(facts),
        ..ctx
    }
}

/// 构造最小 ToolContext：独立的任务登记表、空的账上事实快照；
/// progress 出口指向无人订阅的事件流（工具回报进度是安全空操作）。
/// 注册表按装配的样子补齐内置工具——内省工具（source_list / source_get）
/// 靠它看到来源
pub(crate) fn test_ctx(working_dir: &Path, sessions_root: &Path) -> ToolContext {
    let sources = Arc::new(crate::agent::tools::builtin_registry(Arc::new(
        crate::agent::prompt::DefaultPrompt,
    )));
    test_ctx_with(working_dir, sources, sessions_root)
}

/// 把一份现成的上下文改绑到另一个会话 id：ident 与产物存储一起换，
/// 等价于「用新 id 构造」。只改 ident 不改存储，落盘会进原会话的目录
pub(crate) fn rebind_scope(
    ctx: &mut ToolContext,
    session_id: impl Into<String>,
    sessions_root: &Path,
) {
    let session_id = session_id.into();
    ctx.artifacts = Arc::new(crate::agent::storage::FileArtifactStore::new(
        sessions_root,
        &session_id,
    ));
    ctx.ident.scope_id = session_id;
}

/// 独占工作目录里的上下文，数据根（产物、后台输出的落点）另给一份独占目录。
/// 两个目录随返回值交给调用方，必须绑到变量上活到用例结尾——工具按工作目录
/// 解析相对路径、后台输出往数据根写，目录没了断言就落空
pub(crate) fn test_ctx_in_temp_dir() -> (tempfile::TempDir, tempfile::TempDir, ToolContext) {
    let work_dir = tempfile::tempdir().expect("系统临时目录不可用");
    let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
    let ctx = test_ctx(work_dir.path(), sessions_root.path());
    (work_dir, sessions_root, ctx)
}

/// 带收件箱的独占目录上下文：要断言通知的用例从 bus 取接收端（能力包里只露
/// 唤醒的口，取接收端是会话那一侧的事）。目录本体的约定同上
pub(crate) fn test_ctx_in_temp_dir_with_inbox() -> (
    tempfile::TempDir,
    tempfile::TempDir,
    ToolContext,
    Arc<NoticeBus>,
) {
    let work_dir = tempfile::tempdir().expect("系统临时目录不可用");
    let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
    let sources = Arc::new(crate::agent::tools::builtin_registry(Arc::new(
        crate::agent::prompt::DefaultPrompt,
    )));
    let (ctx, inbox) = test_ctx_with_inbox(work_dir.path(), sources, sessions_root.path());
    (work_dir, sessions_root, ctx, inbox)
}

/// 指定工具箱的上下文：要断言目录里出现某个来源（今天可选来源只剩 MCP）时用
pub(crate) fn test_ctx_with(
    working_dir: &Path,
    sources: Arc<ToolRegistry>,
    sessions_root: &Path,
) -> ToolContext {
    let (ctx, _) = test_ctx_with_inbox(working_dir, sources, sessions_root);
    ctx
}

/// 指定工具箱的上下文，连同它的收件箱：收件箱是实现唤醒出口的那个对象
pub(crate) fn test_ctx_with_inbox(
    working_dir: &Path,
    sources: Arc<ToolRegistry>,
    sessions_root: &Path,
) -> (ToolContext, Arc<NoticeBus>) {
    let session_id = unique_session_id("test");
    let progress = Arc::new(crate::agent::events::event_stream::AgentEventStream::new(
        session_id.clone(),
        "main",
    ));
    // 能力包与生产同构（任务登记 / 后台进程 / 收件箱），只是不出内核
    let inbox = Arc::new(NoticeBus::new(
        session_id.clone(),
        Arc::new(crate::agent::prompt::DefaultPrompt),
    ));
    let tasks = Arc::new(BackgroundRegistry::new(Arc::new(|| {}), inbox.clone()));
    let capabilities = Arc::new(ToolCapabilities {
        background: Arc::new(ProcessExecutor::new(
            session_id.clone(),
            tasks.clone(),
            None,
            std::time::Duration::from_secs(60),
            sessions_root.join(&session_id),
            ShellBackend::new(None),
        )),
        tasks: tasks.clone(),
        inbox: inbox.clone(),
    }) as Arc<dyn std::any::Any + Send + Sync>;
    let visible_sources: std::collections::HashSet<String> = sources
        .source_ids()
        .into_iter()
        .map(|id| id.as_str().to_string())
        .collect();
    let active_sources = visible_sources
        .iter()
        .filter(|source| crate::agent::tools::is_core_source(source))
        .cloned()
        .collect();
    let artifacts = Arc::new(crate::agent::storage::FileArtifactStore::new(
        sessions_root,
        &session_id,
    ));
    let tool_context = ToolContext {
        ident: ToolIdent {
            call_id: "test-call".to_string(),
            scope_id: session_id,
            agent_id: "main".to_string(),
        },
        env: ToolEnv {
            working_dir: working_dir.to_path_buf(),
            has_vision: true,
            cancel: tokio_util::sync::CancellationToken::new(),
            scope_cancel: tokio_util::sync::CancellationToken::new(),
            context_used: 0,
            context_max: 0,
        },
        resources: ToolResources {
            sources,
            visible_sources: Arc::new(visible_sources),
            active_sources: Arc::new(active_sources),
            deferred_sources: Arc::new(Default::default()),
            // 默认按「放弃」返回；需要断言回答的测试自行替换（见 ask_user 测试）
            ask: Arc::new(NoAnswer),
        },
        capabilities,
        artifacts,
        progress,
        // 单元测试直接驱动工具本体（不经执行门），凭据走过测试专用通道
        clearance: wem_agent_core::agent::permission::Clearance::for_test(),
        context: ContextFacts::default(),
    };
    (tool_context, inbox)
}

/// 装一个假的 MCP 来源（一个 operation）。可选来源的用例靠它：内核自带的
/// 来源全是核心能力，可选来源只剩 MCP 这一种，没有内置的可选来源可借。
pub(crate) fn install_optional_source(reg: &ToolRegistry, server: &str, operation: &str) {
    struct Probe(String);

    #[async_trait::async_trait]
    impl Tool for Probe {
        fn name(&self) -> &str {
            &self.0
        }
        fn description(&self) -> &str {
            "probe operation of a fake optional source"
        }
        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }
        fn summary(&self, _: &serde_json::Value, _: &ToolResult) -> String {
            "probe".into()
        }
        async fn execute(&self, _: serde_json::Value, _: &ToolContext) -> ToolResult {
            ToolResult::ok("ok")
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

/// 测试用 AskSink：恒返回「放弃」回执
struct NoAnswer;

#[async_trait::async_trait]
impl AskSink for NoAnswer {
    async fn ask(
        &self,
        _questions: Vec<Question>,
        _auto_resolution_ms: Option<u64>,
    ) -> QuestionReply {
        QuestionReply {
            answers: Vec::new(),
            resolution: QuestionResolution::Dismissed,
        }
    }
}
