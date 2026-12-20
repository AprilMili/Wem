//! 独立装配的场景测试：没有会话、没有数据库，create_agent 起一个 agent，
//! 投递一句话、跑完一轮，从内存记录器读回消息；JsonlRecorder 写后读回与写入一致。
//! 这条路横跨 assembly / runtime / context / model 四域，单测无覆盖。

mod support;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use support::{MockProtocol, Step, isolate_data_root, mock_catalog};
use wem_agent::agent::AgentKind;
use wem_agent::agent::assembly::{
    AgentIdentity, AssemblyEnv, JsonlRecorder, create_agent, load_initial_context,
};
use wem_agent::agent::config::AgentConfig;
use wem_agent::agent::harness::HarnessConfigTable;
use wem_agent::agent::hook::HookEngine;
use wem_agent::agent::inbox::{DeliveryTiming, InputOrigin, QueuedInput};
use wem_agent::agent::message::{AgentMessage, MessageKind, MessageSender};
use wem_agent::agent::runtime::{
    AgentRuntime, Delivered, Delivery, InMemoryRecorder, ModelOutputFact, RecorderBoundary,
    RunRecorder,
};
use wem_agent::agent::sessions::runtime_config::RuntimeConfig;
use wem_agent::agent::tools::ToolRegistry;

fn settings(catalog: wem_agent::agent::endpoints::Catalog) -> RuntimeConfig {
    RuntimeConfig {
        catalog,
        hooks: HookEngine::new(vec![]),
        max_sub_agents: 1,
        idle_timeout_secs: 300,
        context_limits: Default::default(),
        global_policy: Default::default(),
        harness: HarnessConfigTable::default(),
        compaction_selection: None,
        compaction_api: None,
    }
}

/// 没有会话、没有数据库：standalone 配齐环境，create_agent 起一个 agent，
/// 投递一句话跑完一轮，内存记录器按写入顺序读回用户输入与助手回复
#[tokio::test]
async fn a_standalone_agent_runs_a_turn_and_the_in_memory_recorder_reads_it_back() {
    isolate_data_root();
    // 目录本体绑到变量上活到用例结尾：working_dir 在它被删之前必须存在
    let dir = tempfile::tempdir().expect("系统临时目录不可用");
    let provider = Arc::new(MockProtocol::new(vec![Step::Text("修好了".into())]));
    let catalog = mock_catalog(provider, &["mock-1"], None);
    let mut env = AssemblyEnv::standalone(settings(catalog), Arc::new(ToolRegistry::new()));
    let recorder = Arc::new(InMemoryRecorder::default());
    env.recorder = recorder.clone();

    let config = AgentConfig {
        model: "mock-1".to_string(),
        working_dir: dir.path().to_path_buf(),
        ..Default::default()
    };
    let runtime = Arc::new(Mutex::new(create_agent(
        &config,
        AgentIdentity {
            id: "main".to_string(),
            agent_key: None,
            kind: AgentKind::Main,
            initial_context: Vec::new(),
            user_context: Default::default(),
            scope_cancel: CancellationToken::new(),
        },
        &env,
    )));

    let delivered = AgentRuntime::deliver(
        &runtime,
        "standalone",
        Delivery {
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
            on_done: None,
            run_lease: None,
            wake: true,
        },
    )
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
                MessageSender::new(MessageSender::USER),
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
