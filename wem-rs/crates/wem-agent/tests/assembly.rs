//! 独立装配的场景测试：没有会话、没有数据库，standalone 配齐组件集、出生点直接
//! 构造 AgentProfile 调 Agent::assemble 起一个 agent，投递一句话、跑完一轮，从内存
//! 记录器读回消息；JsonlRecorder 写后读回与写入一致。
//! 这条路横跨 assembly / runtime / context / model 四域，单测无覆盖。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use futures::stream;
use tokio_util::sync::CancellationToken;
use wem_agent_core::model::vocabulary::{ModelMessage, Usage};
use wem_agent_core::model::{GenerationEvent, GenerationStream, ModelApi, ModelApiError, ToolDef};
use wem_provider::EndpointConfig;

use wem_agent::agent::assembly::AgentBuilder;
use wem_agent::agent::assembly::birth_refusal;
use wem_agent::agent::assembly::check_registered;
use wem_agent::agent::assembly::standalone::standalone;
use wem_agent::agent::catalog::snapshot::{self, CatalogSnapshot};
use wem_agent::agent::catalog::{ByNameSelector, Catalog, EndpointInfo};
use wem_agent::agent::config::SessionAgentSettings;
use wem_agent::agent::inbox::{DeliveryTiming, InputOrigin, QueuedInput};
use wem_agent::agent::message::{AgentMessage, MessageKind};
use wem_agent::agent::runtime::{
    Agent, AgentProfile, DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS, Delivered, Delivery, InMemoryRecorder,
    ModelOutputFact, RecorderBoundary, RunOutcome, RunRecorder, STANDALONE_SCOPE_ID,
};
use wem_agent::agent::storage::{JsonlRecorder, load_initial_context};

// ─── 假模型：装配这条线只跑一句话，不涉及工具调用与摘要 ─────────────

/// 一句文本就收尾的模型：按名字路由到它，跑完一轮看记录器读回了什么
struct OneLineText(&'static str);

#[async_trait]
impl ModelApi for OneLineText {
    async fn stream_generation(
        &self,
        _system: &str,
        _messages: &[ModelMessage],
        _tools: &[ToolDef],
    ) -> Result<GenerationStream, ModelApiError> {
        let text = self.0.to_string();
        let events = vec![
            Ok(GenerationEvent::TextDelta { text }),
            Ok(GenerationEvent::Done {
                usage: Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                    ..Default::default()
                },
            }),
        ];
        Ok(GenerationStream::new(Box::pin(stream::iter(events))))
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

/// 只声明一个模型的目录，所有请求都由这份假模型应答
fn one_line_catalog(provider: Arc<OneLineText>) -> Catalog {
    Catalog::from_endpoints_with(
        vec![(EndpointConfig::default(), mock_endpoint())],
        Arc::new(move |_, _: &EndpointConfig| provider.clone() as Arc<dyn ModelApi>),
    )
    .expect("装配测试用的模型登记表")
}

fn settings(catalog: wem_agent::agent::catalog::Catalog) -> CatalogSnapshot {
    CatalogSnapshot {
        catalog,
        compaction_selection: None,
        compaction_api: None,
    }
}

/// 独立默认组件集里的端点：只给目录一个可解析的声明，模型随后换成假路由，不碰网络
fn mock_endpoint() -> EndpointInfo {
    EndpointInfo::new("mock", "http://localhost", wem_provider::ModelApiKind::Chat)
        .key("k".into())
        .model("mock-1", 200_000, 8_192)
}

/// 独立使用的 agent：默认组件集打底，模型换成按名字查假目录的路由，记录器换成内存的，
/// 出生档案在调用点直接构造
fn standalone_agent(
    provider: Arc<OneLineText>,
    working_dir: &std::path::Path,
    recorder: Arc<InMemoryRecorder>,
    data_root: &Path,
) -> Agent {
    let mut components =
        standalone("mock-1", vec![mock_endpoint()], data_root).expect("独立默认组件集");
    components.model = Arc::new(ByNameSelector::new(
        SessionAgentSettings {
            model: "mock-1".to_string(),
            ..Default::default()
        },
        snapshot::handle(settings(one_line_catalog(provider))),
    ));
    components.recorder = recorder;
    // 没有名单要校验（全部工具）；出生档案只有这一份，直接交给内核
    Agent::assemble(
        components,
        AgentProfile {
            id: "main".to_string(),
            agent_id: None,
            scope_id: STANDALONE_SCOPE_ID.to_string(),
            working_dir: working_dir.to_path_buf(),
            budget_tokens: None,
            context_max_tokens: None,
            allowed_tools: None,
            denied_tools: Vec::new(),
            system_prompt_override: None,
            tool_schema_budget_tokens: DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS,
            user_context: Default::default(),
            initial_context: Vec::new(),
            scope_cancel: CancellationToken::new(),
        },
    )
}

/// 没有会话、没有数据库：standalone 配齐组件集，出生点构造出生档案调 Agent::assemble，
/// 投递一句话跑完一轮，内存记录器按写入顺序读回用户输入与助手回复
#[tokio::test]
async fn a_standalone_agent_runs_a_turn_and_the_in_memory_recorder_reads_it_back() {
    // 目录本体绑到变量上活到用例结尾：working_dir 在它被删之前必须存在
    let dir = tempfile::tempdir().expect("系统临时目录不可用");
    // 产物（工具超大输出的落盘文件）落在数据根下：独占的临时目录
    let data_root = tempfile::tempdir().expect("系统临时目录不可用");
    let provider = Arc::new(OneLineText("修好了"));
    let recorder = Arc::new(InMemoryRecorder::default());
    let agent = standalone_agent(provider, dir.path(), recorder.clone(), data_root.path());

    let delivered = agent
        .deliver(Delivery {
            input: QueuedInput {
                message: AgentMessage::user("修好失败的测试"),
                priority: 1,
                timing: DeliveryTiming::NextTurn,
                origin: InputOrigin {
                    kind: "user".into(),
                    id: None,
                    display_name: None,
                },
            },
            request_id: None,
            run_lease: None,
            wake: true,
        })
        .await
        .expect("投递");
    match delivered {
        Delivered::Started(run) => tokio::time::timeout(Duration::from_secs(15), run.wait())
            .await
            .expect("一轮应在限时内跑完"),
        other => panic!("空闲 agent 应起一轮，却得到 {other:?}"),
    }

    let messages = recorder.messages();
    assert_eq!(messages.len(), 2, "用户输入 + 助手回复");
    assert_eq!(messages[0].text_content(), Some("修好失败的测试"));
    assert_eq!(messages[1].text_content(), Some("修好了"));
    assert_eq!(recorder.run_outcomes().len(), 1, "一轮一条终态");
}

/// JsonlRecorder：模型输出与压缩边界写进同一个文件，load_initial_context
/// 读回的有效消息与写入一致（摘要取代前导两条，尾部保留）
#[tokio::test]
async fn jsonl_recorder_reads_back_what_was_written_including_compaction_boundaries() {
    let dir = tempfile::tempdir().expect("系统临时目录不可用");
    let path = dir.path().join("history.jsonl");
    let recorder = Arc::new(JsonlRecorder::open(&path).expect("打开记录文件"));

    recorder
        .notice(AgentMessage::user("问题一"))
        .await
        .expect("写入");
    recorder
        .notice(AgentMessage::user("问题二"))
        .await
        .expect("写入");
    let reply = recorder
        .model_output(&ModelOutputFact {
            thinking: String::new(),
            thinking_signature: None,
            text_response: "答复".into(),
            tool_calls: Vec::new(),
        })
        .await
        .expect("写入");
    assert_eq!(reply.text_content(), Some("答复"), "返回进上下文的那条消息");

    // 压缩边界经同一个记录出口写进同一个文件：前三条被摘要取代
    recorder
        .boundary(RecorderBoundary::Compact {
            summary: AgentMessage::compact(
                "[Summary of earlier conversation: 问了两件事，答了一次]",
            ),
            replaced_messages: 3,
        })
        .await
        .expect("写入压缩边界");
    recorder
        .notice(AgentMessage::user("压缩后的问题"))
        .await
        .expect("写入");

    let loaded = load_initial_context(&path).expect("读回");
    assert_eq!(loaded.len(), 2, "摘要 + 压缩后的一条");
    assert_eq!(loaded[0].kind(), &MessageKind::Compact);
    assert_eq!(loaded[1].text_content(), Some("压缩后的问题"));
}

/// 工具名不认识时 build 当场拒、点名可用的：不静默少一个工具
#[test]
fn builder_refuses_unknown_tool_names_and_lists_the_available_ones() {
    let data_root = tempfile::tempdir().expect("系统临时目录不可用");
    let error = AgentBuilder::new("mock-1")
        .endpoint(
            EndpointInfo::new("mock", "http://localhost", wem_provider::ModelApiKind::Chat)
                .key("k".into())
                .model("mock-1", 200_000, 8_192),
        )
        .tools(&["nope"])
        .build(data_root.path())
        .err()
        .expect("不认识的工具名必须拒");
    assert!(error.contains("nope"), "{error}");
    assert!(error.contains("read_file"), "要点名可用的：{error}");
}

/// 独立使用的出生点查名单：两份名单里有不在册的名字就不出生，错误点名并附可用清单——
/// 带着有空缺的名单出生等于能力静默缺失；别名也认
#[test]
fn unregistered_birth_lists_are_refused_by_the_gate() {
    let data_root = tempfile::tempdir().expect("系统临时目录不可用");
    let components =
        standalone("mock-1", vec![mock_endpoint()], data_root.path()).expect("独立默认组件集");
    let refusal = |allowed: Option<&[String]>, denied: &[String]| {
        let mut findings = Vec::new();
        check_registered(&components.tools, allowed, denied, &mut findings);
        birth_refusal(&findings)
    };

    let error = refusal(Some(&["nope".to_string()]), &[]).expect("允许名单里不在册的名字必须拒");
    assert!(
        error.contains("nope") && error.contains("read_file"),
        "{error}"
    );

    let error =
        refusal(None, &["ghost".to_string()]).expect("拒绝名单里不在册的名字同样拒（没拒成）");
    assert!(error.contains("ghost"), "{error}");

    // 别名也认：旧写法在册，照常出生
    assert!(
        refusal(Some(&["read".to_string()]), &[]).is_none(),
        "别名在册，出生"
    );
}

/// agent.prompt 一行问答：拼好文字、带回终态
#[tokio::test]
async fn prompt_asks_and_answers_in_one_call() {
    let dir = tempfile::tempdir().expect("系统临时目录不可用");
    let data_root = tempfile::tempdir().expect("系统临时目录不可用");
    let provider = Arc::new(OneLineText("修好了"));
    let agent = standalone_agent(
        provider,
        dir.path(),
        Arc::new(InMemoryRecorder::default()),
        data_root.path(),
    );
    let reply = agent.prompt("修好失败的测试").await.expect("问答");
    assert_eq!(reply.text, "修好了");
    assert!(
        matches!(reply.outcome, RunOutcome::Completed),
        "{:?}",
        reply.outcome
    );
}
