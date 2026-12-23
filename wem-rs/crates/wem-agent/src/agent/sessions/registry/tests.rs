//! 会话注册表与生命周期的场景测试：装配、隔离、停泊、销毁、文件读取。

use super::*;
use crate::agent::config::{BirthRecord, SessionAgentSettings};

/// 建会话的 model 认清单里的选择串（<端点>/<模型>），落到设置里的是裸模型名
///（roster 与发给 API 的名字都读它）；裸名与空串原样不动
#[tokio::test]
async fn create_session_stores_the_bare_model_name_for_a_prefixed_selection() {
    use crate::agent::catalog::build_catalog;
    use crate::agent::catalog::declaration::{EndpointInfo, test_model};
    use crate::agent::catalog::model_settings::ModelSettings;
    use crate::agent::catalog::snapshot::CatalogSnapshot;
    use wem_provider::ModelApiKind;

    let data_root = tempfile::tempdir().unwrap();
    let mut settings = ModelSettings::default();
    settings.endpoints = vec![EndpointInfo {
        id: "GLM".into(),
        name: "GLM".into(),
        base_url: "https://open.bigmodel.cn/api/anthropic".into(),
        protocol: ModelApiKind::AnthropicMessages,
        models: vec![test_model("glm-5.3", None)],
        ..EndpointInfo::blank("GLM")
    }];
    let mgr = SessionRegistry::with_db(
        crate::repo::init_memory_db(),
        CatalogSnapshot {
            catalog: build_catalog(&settings).expect("装配测试用的模型目录"),
            ..CatalogSnapshot::default()
        },
        SessionSettings::default(),
        crate::agent::tools::ToolRegistry::new(),
        data_root.path(),
        &data_root.path().join("assistant"),
    );

    for (given, stored) in [("GLM/glm-5.3", "glm-5.3"), ("glm-5.3", "glm-5.3"), ("", "")] {
        let id = mgr
            .create_session(AgentRecord {
                settings: SessionAgentSettings {
                    model: given.into(),
                    ..Default::default()
                },
                birth: BirthRecord {
                    working_dir: data_root.path().to_path_buf(),
                    ..Default::default()
                },
            })
            .expect("create session");
        let settings = mgr
            .get_session(&id)
            .unwrap()
            .settings_of(&crate::repo::agent_repo::main_agent_key(&id))
            .expect("主 agent 设置在表里");
        assert_eq!(settings.model, stored, "建会话传入 {given:?}");
    }
}

/// 全局助手创建分流：folder 归 NULL、锚点强制 ~/.wem/workspace（目录落盘）；
/// 文件夹会话维持 folder 派生不变
#[tokio::test]
async fn global_session_branches_folder_and_anchor() {
    let data_root = tempfile::tempdir().unwrap();
    let assistant_dir = data_root.path().join("assistant");
    let mgr = SessionRegistry::new(data_root.path(), &assistant_dir);

    // 助手：请求方 even 带了 working_dir 也被忽略（锚点由 daemon 统一决定）
    let id = mgr
        .create_session(AgentRecord {
            settings: SessionAgentSettings {
                is_global: true,
                ..Default::default()
            },
            birth: BirthRecord {
                working_dir: std::path::PathBuf::from("C:/somewhere/else"),
                ..Default::default()
            },
        })
        .expect("create session");

    let session = mgr.get_session(&id).unwrap();
    let settings = session
        .settings_of(&crate::repo::agent_repo::main_agent_key(&id))
        .expect("主 agent 设置在表里");
    assert!(settings.is_global);
    assert_eq!(
        session
            .working_dir_of(crate::agent::sessions::MAIN_AGENT_ID)
            .await,
        Some(assistant_dir.clone()),
        "出生事实里的工作目录是锚点"
    );
    // 锚点目录确实落盘
    assert!(assistant_dir.is_dir());

    // 对照：文件夹会话 working_dir 正常保留
    let proj = mgr
        .create_session(AgentRecord {
            birth: BirthRecord {
                working_dir: std::path::PathBuf::from("."),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("create folder session");
    let proj_dir = mgr
        .get_session(&proj)
        .unwrap()
        .working_dir_of(crate::agent::sessions::MAIN_AGENT_ID)
        .await
        .expect("主 agent 恒有工作目录");
    assert!(!proj_dir.as_os_str().is_empty());
}

/// 出生事实随登记行持久化：会话换出内存再装载，工作目录、预算、两份名单、身份段
/// 与出生那一刻一致；登记行里存的就是这一份（设置改了也不动它）。主 agent 的拒绝
/// 名单在出生点补上回传通道——它没有上级
#[tokio::test]
async fn birth_facts_survive_an_unload_and_reload() {
    let work = tempfile::tempdir().unwrap();
    let (mgr, _data_root) = registry_with_db();
    let expected = BirthRecord {
        working_dir: work.path().to_path_buf(),
        budget_tokens: Some(50_000),
        system_prompt_override: Some("只看仓库结构".to_string()),
        // 主 agent 点名了一份允许名单：它不再是全量，而是出生时交出的这一份
        allowed_tools: Some(vec!["read_file".to_string(), "glob".to_string()]),
        denied_tools: vec!["grep".to_string(), "send_to_main".to_string()],
    };
    let id = mgr
        .create_session(AgentRecord {
            settings: SessionAgentSettings {
                model: "m1".into(),
                ..Default::default()
            },
            birth: BirthRecord {
                denied_tools: vec!["grep".to_string()],
                ..expected.clone()
            },
        })
        .expect("create session");
    let key = crate::repo::agent_repo::main_agent_key(&id);

    let before = birth_facts_of(&mgr.get_session(&id).unwrap()).await;
    assert_eq!(before, expected, "运行时上的就是出生时交出的那一份");

    // 改设置不动出生事实：登记行里那一段原样
    mgr.set_session_thinking(&id, Some(wem_agent_core::model::ThinkingLevel::High))
        .await
        .unwrap();
    let stored =
        crate::repo::agent_repo::get_record(mgr.deps.db.as_ref().expect("带库的装配"), &key)
            .expect("登记行在");
    assert_eq!(stored.birth, expected);
    assert_eq!(
        stored.settings.thinking,
        Some(wem_agent_core::model::ThinkingLevel::High)
    );

    assert!(mgr.unload_session(&id).await);
    assert!(mgr.load_session(&id).await, "从库重建");
    let after = birth_facts_of(&mgr.get_session(&id).unwrap()).await;
    assert_eq!(after, expected, "重开后出生事实与出生那一刻一致");
    let restored = mgr
        .get_session(&id)
        .unwrap()
        .settings_of(&key)
        .expect("主 agent 设置在表里");
    assert_eq!(restored.model, "m1", "设置也从登记行回来");
}

/// 一个活着的成员此刻的出生事实：从它的运行时投影
async fn birth_facts_of(session: &Session) -> BirthRecord {
    let runtime = session.runtime();
    let rt = runtime.lock().await;
    BirthRecord::from_runtime(&rt)
}

/// 一个成员此刻声明给模型的工具名：走真实的解析路径（与下一步发给模型的同一份）
async fn declared_tool_names(session: &Session, agent_id: &str) -> Vec<String> {
    session
        .context_view(agent_id)
        .await
        .expect("context view")
        .context
        .tool_set
        .defs()
        .iter()
        .map(|def| def.name.clone())
        .collect()
}

/// 一个成员的出生名单（允许、拒绝），从运行时读
async fn birth_lists(
    runtime: &Arc<tokio::sync::Mutex<wem_agent_core::agent::runtime::AgentRuntime>>,
) -> (Option<Vec<String>>, Vec<String>) {
    let rt = runtime.lock().await;
    (rt.allowed_tools.clone(), rt.denied_tools.clone())
}

/// 只有名字的探针工具：名单的用例只看名字，不执行
struct NamedTool(&'static str);

#[async_trait::async_trait]
impl crate::agent::tools::Tool for NamedTool {
    fn name(&self) -> &str {
        self.0
    }
    fn description(&self) -> &str {
        "名单探针"
    }
    fn input_schema(&self) -> serde_json::Value {
        serde_json::json!({"type": "object"})
    }
    fn summary(&self, _: &serde_json::Value, _: &crate::agent::tools::ToolResult) -> String {
        "probe".to_string()
    }
    async fn execute(
        &self,
        _: serde_json::Value,
        _: &crate::agent::tools::ToolContext,
    ) -> crate::agent::tools::ToolResult {
        crate::agent::tools::ToolResult::ok("ok")
    }
}

/// 主 agent 的出生名单：允许 None（全量，跟着注册表走），拒绝只有回传通道。
/// 解析出的工具集里没有 send_to_main，新注册的工具下一步自动出现
#[tokio::test]
async fn the_main_agent_is_born_with_everything_but_the_return_channel() {
    use crate::agent::tools::tool_source::ToolSource;
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let session = mgr.get_session(&id).unwrap();
    assert_eq!(
        birth_lists(&session.runtime()).await,
        (None, vec!["send_to_main".to_string()]),
        "主 agent 的名单是出生事实"
    );

    let names = declared_tool_names(&session, crate::agent::sessions::MAIN_AGENT_ID).await;
    assert!(names.contains(&"spawn_agent".to_string()), "{names:?}");
    assert!(names.contains(&"ask_user".to_string()), "{names:?}");
    assert!(
        !names.contains(&"send_to_main".to_string()),
        "回传通道被拒绝名单拿掉：{names:?}"
    );

    mgr.tool_registry().register_in(
        ToolSource::builtin("probe"),
        Arc::new(NamedTool("probe_newcomer")),
    );
    let names = declared_tool_names(&session, crate::agent::sessions::MAIN_AGENT_ID).await;
    assert!(
        names.contains(&"probe_newcomer".to_string()),
        "全量名单跟着注册表走，新注册的工具自动出现：{names:?}"
    );
}

/// 主 agent 点名了一份允许名单：声明面就是这一份（协议里的 allowed_tools 不再被忽略）
#[tokio::test]
async fn a_main_agent_born_with_an_allow_list_only_declares_those_tools() {
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let id = mgr
        .create_session(AgentRecord {
            birth: BirthRecord {
                allowed_tools: Some(vec!["read_file".to_string(), "glob".to_string()]),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("create session");
    let session = mgr.get_session(&id).unwrap();
    let names = declared_tool_names(&session, crate::agent::sessions::MAIN_AGENT_ID).await;
    assert_eq!(names, vec!["glob".to_string(), "read_file".to_string()]);
}

/// 谁能用哪些工具是出生时的两份名单：主 agent 有派发与管理、没有回传通道；
/// 子 agent 恒有回传通道，派发、管理与用户通道都不在它的允许名单里
#[tokio::test]
async fn agent_communication_tools_follow_the_birth_lists() {
    let (mgr, _data_root) = crate::tests::registry_with_model();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let session = mgr.get_session(&id).unwrap();

    let main = declared_tool_names(&session, crate::agent::sessions::MAIN_AGENT_ID).await;
    assert!(main.contains(&"send_to_sub_agent".to_string()));
    assert!(main.contains(&"release_agent".to_string()));
    assert!(main.contains(&"stop_sub_agent".to_string()));
    assert!(!main.contains(&"send_to_main".to_string()));
    for name in [
        "fork_current",
        "release_agent",
        "send_to_main",
        "send_to_sub_agent",
        "stop_sub_agent",
        "spawn_agent",
    ] {
        let entry = mgr
            .tool_registry()
            .get(name)
            .unwrap_or_else(|| panic!("{name} 应注册"));
        assert!(
            entry.source.is_none(),
            "{name} 应是运行时协议操作，不属于任何来源"
        );
    }
    assert!(
        !mgr.tool_registry()
            .source_ids()
            .iter()
            .any(|source_id| source_id.as_str().starts_with("runtime:"))
    );

    let sub_id = session
        .spawn_sub_agent("只看名单，不必真跑", None, None, None)
        .await
        .expect("spawn sub agent");
    let entry = session.sub_agents.get(&sub_id).unwrap().value().clone();
    let runtime = entry.lock().await.runtime.clone().unwrap();
    let (allowed, denied) = birth_lists(&runtime).await;
    let allowed = allowed.expect("子 agent 的允许名单恒有");
    assert_eq!(denied, Vec::<String>::new(), "子 agent 没有拒绝名单");
    assert!(allowed.contains(&"send_to_main".to_string()), "{allowed:?}");
    for name in [
        "spawn_agent",
        "fork_current",
        "release_agent",
        "stop_sub_agent",
        "send_to_sub_agent",
        "agent_list",
        "ask_user",
    ] {
        assert!(
            !allowed.contains(&name.to_string()),
            "{name} 不该在子 agent 的名单里: {allowed:?}"
        );
    }
    let sub = declared_tool_names(&session, &sub_id).await;
    assert!(sub.contains(&"send_to_main".to_string()));
    assert!(!sub.contains(&"spawn_agent".to_string()));
}

/// 派发方用改名前的旧名点名（file_read）：出生名单按注册表的规范名落
///（旧名直接求交会被静默剔除，子 agent 因此丢掉读文件工具——实测八个子 agent
/// 里五个报「没有 read_file」的根因）
#[tokio::test]
async fn a_sub_agent_requested_with_stale_names_is_born_with_the_canonical_ones() {
    let (mgr, _data_root) = crate::tests::registry_with_model();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let session = mgr.get_session(&id).unwrap();
    let sub_id = session
        .spawn_sub_agent(
            "读一个文件",
            Some(vec!["file_read".to_string(), "file_write".to_string()]),
            None,
            None,
        )
        .await
        .expect("spawn sub agent");
    let entry = session.sub_agents.get(&sub_id).unwrap().value().clone();
    let runtime = entry.lock().await.runtime.clone().unwrap();
    let (allowed, _) = birth_lists(&runtime).await;
    assert_eq!(
        allowed,
        Some(vec![
            "read_file".to_string(),
            "write_file".to_string(),
            "send_to_main".to_string()
        ]),
        "旧名归一成规范名；回传通道不受收窄裁剪"
    );
}

/// 出生校验：派发时点名的工具不在册、或在册但子 agent 拿不到，spawn 当场报错点名，
/// 不让 agent 带着有空缺的名单出生
#[tokio::test]
async fn spawning_with_a_tool_the_sub_agent_cannot_have_is_refused_by_name() {
    let (mgr, _data_root) = crate::tests::registry_with_model();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let session = mgr.get_session(&id).unwrap();

    let error = session
        .spawn_sub_agent("t", Some(vec!["nope".to_string()]), None, None)
        .await
        .expect_err("不在册的名字必须拒");
    assert!(error.contains("nope"), "{error}");
    assert!(error.contains("不在注册表"), "{error}");
    assert!(error.contains("read_file"), "要列出可用的：{error}");

    let error = session
        .spawn_sub_agent("t", Some(vec!["spawn_agent".to_string()]), None, None)
        .await
        .expect_err("派发工具只属于主 agent");
    assert!(error.contains("spawn_agent"), "{error}");
    let error = session
        .spawn_sub_agent("t", Some(vec!["ask_user".to_string()]), None, None)
        .await
        .expect_err("用户通道只属于主 agent");
    assert!(error.contains("ask_user"), "{error}");
    assert_eq!(session.sub_count(), 0, "没出生就不入表");
}

/// 主 agent 的出生名单里有不在册的名字：建会话当场拒，不留半个会话
#[tokio::test]
async fn a_main_agent_born_with_an_unregistered_tool_name_is_refused() {
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let error = mgr
        .create_session(AgentRecord {
            birth: BirthRecord {
                allowed_tools: Some(vec!["ghost".to_string()]),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect_err("不在册的名字必须拒");
    assert!(
        error.contains("ghost") && error.contains("read_file"),
        "{error}"
    );
    assert!(mgr.list_session_summaries(None).unwrap().is_empty());
}

/// 会话的出生不因模型拒：模型解不出来照常建会话（名册上看得到、/model 改得了），
/// 名册那一行一条 Error；会话出生里能拦的只有名单
#[tokio::test]
async fn a_session_is_born_even_when_its_model_does_not_resolve() {
    let (mgr, data_root) = crate::tests::registry_with_model();
    let id = mgr
        .create_session(AgentRecord {
            settings: SessionAgentSettings {
                model: "m-a".into(),
                ..Default::default()
            },
            birth: BirthRecord {
                working_dir: data_root.path().to_path_buf(),
                ..Default::default()
            },
        })
        .expect("模型解不出来也建会话");
    let readiness = mgr
        .get_session(&id)
        .unwrap()
        .readiness_of(crate::agent::sessions::MAIN_AGENT_ID)
        .await;
    assert_eq!(readiness.len(), 1, "{readiness:?}");
    assert_eq!(readiness[0].level, crate::agent::assembly::Level::Error);
    assert!(readiness[0].message.contains("m-a"), "{readiness:?}");
}

#[tokio::test]
async fn agent_events_are_isolated_by_explicit_subscription() {
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let a = mgr
        .create_session(AgentRecord::default())
        .expect("create session a");
    let b = mgr
        .create_session(AgentRecord::default())
        .expect("create session b");
    let mut events_a = mgr.get_event_sender(&a).unwrap().subscribe();
    let mut events_b = mgr.get_event_sender(&b).unwrap().subscribe();

    mgr.get_session(&a).unwrap().event_sender().send(
        crate::agent::events::AgentUpdate::RunSettled {
            outcome: crate::agent::runtime::RunOutcome::Completed,
        },
    );
    mgr.get_session(&b)
        .unwrap()
        .event_sender()
        .send(crate::agent::events::AgentUpdate::TextDelta { text: "x".into() });

    let event_a = events_a.recv().await.unwrap();
    let event_b = events_b.recv().await.unwrap();
    assert_eq!(event_a.scope_id, a);
    assert_eq!(event_b.scope_id, b);
    assert_eq!(event_a.agent_id, "main");
    assert_eq!(event_b.agent_id, "main");
}

/// daemon 退休前的交代：仍在跑的后台任务要留下「被中断」的历史说明。
/// 否则下一轮模型只看到 interrupted 状态位，不知道任务为什么没有结果
#[tokio::test]
async fn retirement_notes_interrupted_tasks() {
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let session = mgr.get_session(&id).unwrap();
    let _guard = session
        .tasks
        .clone()
        .spawn(wem_agent_core::agent::background::BackgroundSpawn {
            agent_id: "main".into(),
            kind: wem_agent_core::agent::background::BackgroundKind::background_command(),
            summary: "cargo test".into(),
            output: None,
            stop: None,
            deadline: None,
        });

    assert_eq!(
        mgr.note_interrupted_tasks(),
        1,
        "一个进行中任务应写一条说明"
    );
}

#[tokio::test]
async fn destroy_removes_session_data_dir() {
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let dir = mgr.deps.sessions_root.join(&id);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("probe"), b"x").unwrap();

    assert!(mgr.destroy_session(&id).await);
    assert!(!dir.exists(), "会话销毁后数据目录应被删除");
}

#[tokio::test]
async fn unload_session_requires_idle() {
    use crate::agent::runtime::AgentRunState;

    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let runtime = mgr.get_session(&id).unwrap().runtime();
    runtime.lock().await.set_state(AgentRunState::Running);
    assert!(!mgr.unload_session(&id).await);

    runtime.lock().await.set_state(AgentRunState::Idle);
    assert!(mgr.unload_session(&id).await);
    assert!(mgr.get_session(&id).is_none());
}

#[tokio::test]
async fn unload_then_load_restores_persisted_session() {
    let (mgr, _data_root) = registry_with_db();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");

    assert!(mgr.unload_session(&id).await);
    assert!(mgr.load_session(&id).await);
    assert!(mgr.session_snapshot(&id).await.is_ok());
}

fn registry_with_db() -> (SessionRegistry, tempfile::TempDir) {
    crate::tests::registry_with_db(SessionSettings::default())
}

/// 卸载不断订阅：卸载前挂上的接收端，在会话换出内存、再从库重建之后照常
/// 收事件——同一个纪元、序号接着走，断线补发还补得到卸载前的那一条
#[tokio::test]
async fn unloading_parks_the_channels_and_a_reload_continues_the_same_stream() {
    let (mgr, _data_root) = registry_with_db();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let mut events = mgr
        .subscribe_agent_events(&id, "main")
        .await
        .expect("main events");
    let mut metadata = mgr.subscribe_session_metadata(&id).await.expect("metadata");
    let epoch = mgr.get_event_sender(&id).unwrap().epoch().to_string();
    mgr.get_event_sender(&id)
        .unwrap()
        .send(crate::agent::events::AgentUpdate::TextDelta {
            text: "卸载前".into(),
        });
    assert_eq!(events.recv().await.expect("event channel open").seq, 1);

    assert!(mgr.unload_session(&id).await);
    assert!(mgr.get_session(&id).is_none(), "会话表不再持有它的 runtime");

    assert!(mgr.load_session(&id).await);
    let stream = mgr.get_event_sender(&id).unwrap();
    assert_eq!(stream.epoch(), epoch, "重建认领停泊的通道：纪元不变");
    assert_eq!(stream.last_seq(), 1, "序号从停泊时接着走");
    assert!(
        metadata.try_recv().is_ok(),
        "会话回到内存：推一次全量名册，让还挂着的订阅者对齐"
    );

    stream.send(crate::agent::events::AgentUpdate::TextDelta {
        text: "卸载后".into(),
    });
    let after = events.recv().await.expect("卸载前挂上的接收端仍然收得到");
    assert_eq!((after.epoch.as_str(), after.seq), (epoch.as_str(), 2));
    let replayed = mgr
        .replay_agent_events(&id, "main", &epoch, 0)
        .await
        .expect("同一个纪元，卸载前的那一条补得回来");
    assert_eq!(
        replayed.iter().map(|event| event.seq).collect::<Vec<_>>(),
        [1, 2]
    );
}

/// 闲置回收的闸门：有 Run 在跑的、闲置未满的、还等着定时提醒的都不卸；
/// 三样都不占的才换出内存
#[tokio::test]
async fn idle_unload_takes_only_sessions_that_are_idle_and_free() {
    use crate::agent::runtime::AgentRunState;
    use crate::agent::sessions::notice_bus::Notice;
    use std::time::Duration;

    let (mgr, _data_root) = registry_with_db();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let runtime = mgr.get_session(&id).unwrap().runtime();
    let idle = Duration::ZERO;

    runtime.lock().await.set_state(AgentRunState::Running);
    assert_eq!(mgr.unload_idle_sessions(idle).await, 0, "有 Run 在跑");

    runtime.lock().await.set_state(AgentRunState::Idle);
    assert_eq!(
        mgr.unload_idle_sessions(Duration::from_secs(3600)).await,
        0,
        "闲置未满"
    );
    assert!(mgr.get_session(&id).is_some());

    let session = mgr.get_session(&id).unwrap();
    session.inbox.notify_after(
        Duration::from_secs(3600),
        Notice::timer(None, "回来看构建".into()),
        session.session_cancel.clone(),
    );
    assert_eq!(mgr.unload_idle_sessions(idle).await, 0, "有提醒还没到点");
    assert!(
        !mgr.unload_session(&id).await,
        "显式卸载同样不放行：换了内存，这个提醒就没了"
    );

    // 测试里直接撤销提醒（正式路径是到点投递或销毁），等它退出登记
    session.session_cancel.cancel();
    for _ in 0..100 {
        if !session.inbox.has_pending_notices() {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(mgr.unload_idle_sessions(idle).await, 1);
    assert!(mgr.get_session(&id).is_none());
}

/// 停泊表有上限：满了之后闲置的会话照常驻留，不挤掉别人的通道——
/// 被挤掉的订阅者会静默失联
#[tokio::test]
async fn a_full_parking_table_stops_unloading_instead_of_evicting_subscribers() {
    use std::time::Duration;

    let (mgr, _data_root) = registry_with_db();
    let mut watchers = Vec::new();
    let mut ids = Vec::new();
    for _ in 0..=PARKED_CHANNELS_LIMIT {
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        watchers.push(mgr.subscribe_session_metadata(&id).await.expect("metadata"));
        ids.push(id);
    }

    assert_eq!(
        mgr.unload_idle_sessions(Duration::ZERO).await,
        PARKED_CHANNELS_LIMIT
    );
    let resident: Vec<&String> = ids
        .iter()
        .filter(|id| mgr.get_session(id).is_some())
        .collect();
    assert_eq!(resident.len(), 1, "超出上限的那一个留在内存里");
    assert_eq!(mgr.parked.len(), PARKED_CHANNELS_LIMIT);
    assert!(
        mgr.parked.iter().all(|entry| entry.has_subscribers()),
        "先到的订阅者一个都没被挤掉"
    );
}

/// 销毁一个已卸载的会话：停泊的通道一并撤掉，订阅者收到的是通道关闭
#[tokio::test]
async fn destroying_an_unloaded_session_closes_its_parked_channels() {
    let (mgr, _data_root) = registry_with_db();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let mut events = mgr
        .subscribe_agent_events(&id, "main")
        .await
        .expect("main events");
    assert!(mgr.unload_session(&id).await);
    assert!(mgr.parked.contains_key(&id));

    assert!(mgr.destroy_session(&id).await);
    assert!(mgr.parked.is_empty());
    assert!(matches!(
        events.recv().await,
        Err(tokio::sync::broadcast::error::RecvError::Closed)
    ));
}

/// 停泊只为还挂着的订阅者存在：最后一个接收端没了，下一轮回收就把通道清掉；
/// 之后再装载就当第一次建（新的纪元），不报错
#[tokio::test]
async fn parked_channels_are_reclaimed_once_nobody_is_watching() {
    use std::time::Duration;

    let (mgr, _data_root) = registry_with_db();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let events = mgr
        .subscribe_agent_events(&id, "main")
        .await
        .expect("main events");
    let epoch = mgr.get_event_sender(&id).unwrap().epoch().to_string();
    assert!(mgr.unload_session(&id).await);

    assert_eq!(mgr.unload_idle_sessions(Duration::ZERO).await, 0);
    assert!(mgr.parked.contains_key(&id), "还有订阅者：留着");

    drop(events);
    assert_eq!(mgr.unload_idle_sessions(Duration::ZERO).await, 0);
    assert!(!mgr.parked.contains_key(&id), "没人看了：回收");

    assert!(mgr.load_session(&id).await);
    assert_ne!(
        mgr.get_event_sender(&id).unwrap().epoch(),
        epoch,
        "停泊流没了就新建：认领是幂等的"
    );
}

/// 登记行读不出来就拒绝装载（fail-closed）：行缺失与坏 JSON 两条路径都不得
/// 用 `AgentRecord::default()` 顶上，也不得留下半个会话
#[tokio::test]
async fn loading_refuses_when_agent_record_is_broken_or_missing()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::Builder::new()
        .prefix("wem-config-broken-")
        .tempdir()
        .expect("系统临时目录不可用");
    let path = dir.path().join("wem.db");
    let db = crate::repo::init_db(&path.to_string_lossy())?;
    let mgr = SessionRegistry::with_db(
        db,
        CatalogSnapshot::default(),
        SessionSettings::default(),
        crate::agent::tools::ToolRegistry::new(),
        dir.path(),
        &dir.path().join("assistant"),
    );
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    assert!(
        mgr.unload_session(&id).await,
        "先卸载，让下次 load 真去读库"
    );
    let key = crate::repo::agent_repo::main_agent_key(&id);

    // 坏 JSON：读登记行出错 → 拒绝装载
    {
        let conn = rusqlite::Connection::open(&path)?;
        conn.execute(
            "UPDATE agents SET config = '{ broken' WHERE id = ?1",
            [&key],
        )?;
    }
    assert!(
        !mgr.load_session(&id).await,
        "读登记行出错必须拒绝装载，而不是拿默认值顶上"
    );
    assert!(mgr.get_session(&id).is_none(), "失败后不得留下会话");

    // 行缺失：同样拒绝
    {
        let conn = rusqlite::Connection::open(&path)?;
        conn.execute("DELETE FROM agents WHERE id = ?1", [&key])?;
    }
    assert!(!mgr.load_session(&id).await, "登记行缺失同样拒绝装载");
    assert!(mgr.get_session(&id).is_none(), "失败后不得留下会话");
    Ok(())
}

// ─── 权限规则热重载 ──────────────────────────────────────────

/// 写一份文件夹权限配置：deny read_file
fn deny_read_file_in(working_dir: &std::path::Path) {
    std::fs::create_dir_all(working_dir.join(".wem")).expect("建 .wem 目录");
    std::fs::write(
        working_dir.join(".wem").join("permissions.json"),
        r#"{"deny": ["read_file"]}"#,
    )
    .expect("写文件夹权限配置");
}

/// 热重载后同一成员下一次判定按新规则：文件夹权限文件加了 deny，重载把新规则推进
/// 会话的引擎——审批沉淀的 Session 规则留着；挂着等用户点头的审批按新规则重判，
/// 新规则拒绝的直接送出拒绝，不再等用户
#[tokio::test]
async fn reloaded_rules_reach_the_engine_and_rejudge_a_pending_approval() {
    use crate::agent::permission::{
        ApprovalDecision, Behavior, Decision, DecisionReason, RuleSource, RuleValue, ToolFacts,
    };
    use wem_agent_core::agent::runtime::{AgentRunState, ApprovalRequest, PendingInteraction};

    let dir = tempfile::tempdir().unwrap();
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let id = mgr
        .create_session(AgentRecord {
            birth: BirthRecord {
                working_dir: dir.path().to_path_buf(),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("create session");
    let session = mgr.get_session(&id).unwrap();
    let runtime = session.runtime();
    let permission = runtime.lock().await.permission();
    // 审批沉淀一条 Session allow：它要活过重载
    permission
        .lock()
        .await
        .apply_approval(&ApprovalDecision::AllowAlways {
            rule: RuleValue::tool("write_file"),
        });
    // 挂起一条等用户点头的 read_file 审批
    let (tx, rx) = tokio::sync::oneshot::channel();
    {
        let mut rt = runtime.lock().await;
        rt.pending_interaction
            .claim(PendingInteraction::Approval {
                request: ApprovalRequest {
                    approval_id: "approval-1".to_string(),
                    tool_name: "read_file".to_string(),
                    args: serde_json::json!({"files": [{"path": "a.txt"}]}),
                    message: String::new(),
                    reason: DecisionReason::SafetyCheck {
                        reason: "探针".to_string(),
                    },
                    suggestions: Vec::new(),
                },
                reply: tx,
            })
            .expect("槽空着");
        rt.set_state(AgentRunState::WaitingForUser);
    }
    let read_file = ToolFacts {
        name: "read_file",
        paths: &[],
        command: None,
        provider_verdict: None,
    };
    assert!(
        matches!(
            permission.lock().await.check(&read_file),
            Decision::Allow { .. }
        ),
        "重载前：没规则，放行"
    );

    deny_read_file_in(dir.path());
    session.reload_permission_rules().await;

    assert!(
        matches!(
            permission.lock().await.check(&read_file),
            Decision::Deny { .. }
        ),
        "热重载后同一成员下一次判定按新规则"
    );
    let rules = permission.lock().await.snapshot().rules;
    assert!(
        rules
            .iter()
            .any(|rule| rule.source == RuleSource::Session && rule.behavior == Behavior::Allow),
        "审批沉淀活着: {rules:?}"
    );
    assert!(
        matches!(rx.await, Ok(ApprovalDecision::Deny)),
        "挂起的审批按新规则重判：拒绝直接送出，不再等用户"
    );
    let rt = runtime.lock().await;
    assert!(!rt.pending_interaction.is_pending(), "槽已取走");
    assert_eq!(rt.state(), AgentRunState::Running, "等用户的运行态复位");
}

/// 注册表的热重载覆盖所有会话：规则推在后台任务里，等它落进每个会话的引擎
#[tokio::test]
async fn a_registry_reload_reaches_every_session() {
    use crate::agent::catalog::declaration::{EndpointInfo, test_model};
    use crate::agent::permission::{Decision, ToolFacts};
    use wem_provider::ModelApiKind;

    let dir = tempfile::tempdir().unwrap();
    deny_read_file_in(dir.path());
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let ids: Vec<String> = (0..2)
        .map(|_| {
            mgr.create_session(AgentRecord {
                birth: BirthRecord {
                    working_dir: dir.path().to_path_buf(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .expect("create session")
        })
        .collect();

    // 热重载要构建目录：给一份最小的端点表（与建目录的其他用例同一形状）
    let mut model = ModelSettings::default();
    model.endpoints = vec![EndpointInfo {
        id: "mock".into(),
        name: "mock".into(),
        base_url: "http://localhost".into(),
        protocol: ModelApiKind::Chat,
        models: vec![test_model("mock-1", None)],
        ..EndpointInfo::blank("mock")
    }];
    mgr.reload(&model, &SessionSettings::default())
        .expect("reload");

    let read_file = ToolFacts {
        name: "read_file",
        paths: &[],
        command: None,
        provider_verdict: None,
    };
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    for id in &ids {
        let permission = mgr
            .get_session(id)
            .unwrap()
            .runtime()
            .lock()
            .await
            .permission();
        loop {
            if matches!(
                permission.lock().await.check(&read_file),
                Decision::Deny { .. }
            ) {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "重载的规则应在期限内推进会话 {id} 的引擎"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }
}

/// 注册表的热重载把新的上下文管理器配置推到每个会话的每个成员：同一成员的手动
/// 压缩按新配置保留尾部（默认 4 → 2），审批沉淀不受影响（那是权限引擎的事）。
/// 配置推在后台任务里，等到它落进成员的管理器为止
#[tokio::test]
async fn a_registry_reload_pushes_the_context_config_to_every_member() {
    use crate::agent::catalog::declaration::{EndpointInfo, test_model};
    use crate::agent::permission::{ApprovalDecision, Behavior, RuleSource, RuleValue};
    use wem_agent_core::agent::runtime::{CompactMode, ContextManagerConfig, Prompt, PromptText};
    use wem_agent_core::model::vocabulary::ModelMessage;
    use wem_agent_core::model::{GenerationStream, ModelApi, ModelApiError, ToolDef};
    use wem_provider::ModelApiKind;

    /// 摘要替身：永远给一段短摘要
    struct SummaryApi;

    #[async_trait::async_trait]
    impl ModelApi for SummaryApi {
        async fn stream_generation(
            &self,
            _system: &str,
            _messages: &[ModelMessage],
            _tools: &[ToolDef],
        ) -> Result<GenerationStream, ModelApiError> {
            unreachable!("压缩不走流式生成");
        }

        async fn complete_generation(
            &self,
            _system: &str,
            _messages: &[ModelMessage],
            _tools: &[ToolDef],
        ) -> Result<String, ModelApiError> {
            Ok("摘要".into())
        }
    }

    let (mgr, _data_root) = crate::tests::registry_with_model();
    let id = mgr
        .create_session(AgentRecord::default())
        .expect("create session");
    let session = mgr.get_session(&id).unwrap();
    let sub_id = session
        .spawn_sub_agent("只看配置，不必真跑", None, None, None)
        .await
        .expect("spawn sub agent");

    // 审批沉淀：重载前放行过一次 write_file，重载后这条 Session 规则还在
    let main_runtime = session.runtime();
    let permission = main_runtime.lock().await.permission();
    permission
        .lock()
        .await
        .apply_approval(&ApprovalDecision::AllowAlways {
            rule: RuleValue::tool("write_file"),
        });

    // 热重载要构建目录：给一份最小的端点表（与建目录的其他用例同一形状）
    let mut model = ModelSettings::default();
    model.endpoints = vec![EndpointInfo {
        id: "mock".into(),
        name: "mock".into(),
        base_url: "http://localhost".into(),
        protocol: ModelApiKind::Chat,
        models: vec![test_model("mock-1", None)],
        ..EndpointInfo::blank("mock")
    }];
    // 派出的子 agent 会真起一轮、走这张目录里的模型：图片降级文案与 daemon 装配同一句，
    // 缺了真模型接口投影图片时会当场失败
    model.no_vision_text =
        Some(crate::agent::prompt::DefaultPrompt.text(PromptText::NoVisionSupport));
    let settings = SessionSettings {
        context: ContextManagerConfig {
            compact_keep_tail: 2,
            ..ContextManagerConfig::default()
        },
        ..SessionSettings::default()
    };
    mgr.reload(&model, &settings).expect("reload");

    // 配置推在后台任务里：手动压缩保留的尾部条数就是配置落没落的证据
    //（默认保留 4 条 → 压完 5 条；新配置保留 2 条 → 压完 3 条）
    let sub_runtime = session.sub_agents.get(&sub_id).unwrap().value().clone();
    let sub_runtime = sub_runtime.lock().await.runtime.clone().unwrap();
    let api: Arc<dyn ModelApi> = Arc::new(SummaryApi);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    for runtime in [main_runtime.clone(), sub_runtime] {
        loop {
            let manager = runtime.lock().await.context_handle();
            manager
                .replace_all(
                    (0..6)
                        .map(|_| crate::agent::message::AgentMessage::user("字".repeat(200)))
                        .collect(),
                )
                .await;
            let compacted = manager
                .compact(CompactMode::Immediate, api.clone())
                .await
                .unwrap_or(false);
            if compacted && manager.messages().await.len() == 3 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "热重载的配置应在期限内推进成员的上下文管理器"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    let rules = permission.lock().await.snapshot().rules;
    assert!(
        rules
            .iter()
            .any(|rule| rule.source == RuleSource::Session && rule.behavior == Behavior::Allow),
        "审批沉淀活着: {rules:?}"
    );
}

// ─── 文件系统只读视图（fs.list / fs.read）───────────────────

/// 一个工作目录在临时目录里的会话
fn session_in(dir: &std::path::Path) -> (SessionRegistry, String, tempfile::TempDir) {
    let (mgr, data_root) = registry_with_db();
    let id = mgr
        .create_session(AgentRecord {
            birth: BirthRecord {
                working_dir: dir.to_path_buf(),
                ..Default::default()
            },
            ..Default::default()
        })
        .expect("create session");
    (mgr, id, data_root)
}

/// 越界一律拒：`..` 与工作目录之外的绝对路径都进不去（与 read_file 同一条边界）
#[tokio::test]
async fn fs_paths_outside_the_working_dir_are_refused() {
    use crate::agent::sessions::FileReadError;

    let dir = tempfile::tempdir().unwrap();
    let (mgr, id, _data_root) = session_in(dir.path());
    std::fs::write(dir.path().join("inside.txt"), "hi").unwrap();
    let outside = dir.path().parent().unwrap().join("wem-fs-outside.txt");
    std::fs::write(&outside, "nope").unwrap();

    for path in ["../wem-fs-outside.txt", outside.to_str().unwrap()] {
        let error = mgr.fs_read(&id, path).await.expect_err("越界必须拒");
        assert!(
            matches!(error, FileReadError::Denied(_)),
            "{path} 应被边界拒: {error}"
        );
    }
    // 工作目录内的相对路径照常
    assert_eq!(mgr.fs_read(&id, "inside.txt").await.unwrap().content, "hi");
    let _ = std::fs::remove_file(&outside);
}

/// 大目录分页：按名字稳定排序，翻页不漏也不重；隐藏文件照样列出来
#[tokio::test]
async fn fs_list_pages_a_large_directory_without_gaps_or_repeats() {
    let dir = tempfile::tempdir().unwrap();
    let (mgr, id, _data_root) = session_in(dir.path());
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    std::fs::write(dir.path().join(".hidden"), "x").unwrap();
    for index in 0..120 {
        std::fs::write(dir.path().join(format!("f{index:04}.txt")), "x").unwrap();
    }

    // 每页 50 条，翻到没有更多为止
    let mut seen: Vec<String> = Vec::new();
    let mut offset = 0usize;
    loop {
        let page = mgr
            .fs_list(&id, "", offset, Some(50))
            .await
            .expect("列目录");
        assert!(page.entries.len() <= 50);
        seen.extend(page.entries.iter().map(|entry| entry.name.clone()));
        offset += page.entries.len();
        if !page.has_more {
            break;
        }
        assert!(!page.entries.is_empty(), "说还有更多就不能给空页");
    }

    // 121 个条目（120 个文件 + 一个隐藏文件）+ 1 个目录，一个不漏、一个不重
    assert_eq!(seen.len(), 122, "翻页把条目漏了或重复了: {seen:?}");
    let unique: std::collections::BTreeSet<&String> = seen.iter().collect();
    assert_eq!(unique.len(), 122);
    assert!(seen.iter().any(|name| name == ".hidden"));

    // 同一目录两次同一页顺序一致（分页稳定的前提）
    let first = mgr.fs_list(&id, "", 0, Some(20)).await.expect("第一页");
    let again = mgr.fs_list(&id, "", 0, Some(20)).await.expect("第一页");
    assert_eq!(first, again, "同一页两次调用必须一模一样");

    // 小目录一页给完，没有更多
    let small = mgr.fs_list(&id, "sub", 0, None).await.expect("列子目录");
    assert!(!small.has_more);
    assert!(small.entries.is_empty());
}

/// 目录一页的上限：客户端要一万条也只给一页，剩下的靠 has_more 继续拉
#[tokio::test]
async fn fs_list_caps_a_page_at_the_limit() {
    let dir = tempfile::tempdir().unwrap();
    let (mgr, id, _data_root) = session_in(dir.path());
    for index in 0..520 {
        std::fs::write(dir.path().join(format!("f{index:04}.txt")), "x").unwrap();
    }

    let listing = mgr.fs_list(&id, "", 0, Some(10_000)).await.expect("列目录");
    assert_eq!(listing.entries.len(), 500, "一页最多 500 条");
    assert!(listing.has_more, "520 个条目超过一页，必须说还有更多");
}

/// 大文件：正文只给一段，截断标记与真实总大小一起交出去（前端据此出「打开全部」）
#[tokio::test]
async fn fs_read_marks_truncation_and_reports_the_real_size() {
    let dir = tempfile::tempdir().unwrap();
    let (mgr, id, _data_root) = session_in(dir.path());

    // 行数超上限
    let body: String = (0..6000).map(|line| format!("line {line}\n")).collect();
    std::fs::write(dir.path().join("many_lines.txt"), &body).unwrap();
    let many = mgr.fs_read(&id, "many_lines.txt").await.expect("读文件");
    assert!(many.truncated, "行数超上限必须报截断");
    assert_eq!(many.size_bytes, body.len() as u64, "总大小报真实的那个");
    assert!(many.returned_bytes < many.size_bytes);
    assert!(many.content.starts_with("line 0\n"));
    assert!(!many.is_binary);

    // 字节超上限（单行、没有换行，行数上限管不到）
    let long = "x".repeat(300 * 1024);
    std::fs::write(dir.path().join("one_line.txt"), &long).unwrap();
    let wide = mgr.fs_read(&id, "one_line.txt").await.expect("读长行");
    assert!(wide.truncated, "字节超上限必须报截断");
    assert_eq!(wide.size_bytes, long.len() as u64);
    assert!(wide.returned_bytes < wide.size_bytes);

    // 小文件原样给全
    std::fs::write(dir.path().join("small.txt"), "hello\n").unwrap();
    let small = mgr.fs_read(&id, "small.txt").await.expect("读小文件");
    assert!(!small.truncated);
    assert_eq!(small.content, "hello\n");
    assert_eq!(small.returned_bytes, small.size_bytes);
}

/// 二进制：只给标记与大小，不回正文（不当文本硬塞一坨乱码）
#[tokio::test]
async fn fs_read_returns_a_marker_for_binary_files() {
    let dir = tempfile::tempdir().unwrap();
    let (mgr, id, _data_root) = session_in(dir.path());
    std::fs::write(dir.path().join("blob.bin"), [0u8, 159, 146, 150, 0, 1, 2]).unwrap();

    let file = mgr.fs_read(&id, "blob.bin").await.expect("读二进制");
    assert!(file.is_binary);
    assert!(file.content.is_empty(), "二进制不返回正文");
    assert_eq!(file.size_bytes, 7);
}

/// daemon.activity：在跑的会话与后台任务各算各的，落定之后归零
#[tokio::test]
async fn activity_counts_sessions_with_work_in_flight() {
    use wem_agent_core::agent::background::{BackgroundKind, BackgroundStatus, BackgroundTask};

    let dir = tempfile::tempdir().unwrap();
    let (mgr, id, _data_root) = session_in(dir.path());
    assert_eq!((mgr.running_sessions(), mgr.running_tasks()), (0, 0));

    let session = mgr.get_session(&id).expect("会话在内存里");
    session.tasks.register(BackgroundTask {
        id: "t1".into(),
        agent_id: "main".into(),
        kind: BackgroundKind::background_command(),
        summary: "sleep 60".into(),
        status: BackgroundStatus::Running,
        output: None,
        stop: None,
        started_at: "10:00".into(),
        updated_at: "10:00".into(),
    });
    assert_eq!(
        (mgr.running_sessions(), mgr.running_tasks()),
        (1, 1),
        "有任务在跑就计入"
    );

    assert!(
        session
            .tasks
            .settle("t1", BackgroundStatus::Done { exit: Some(0) })
    );
    assert_eq!(
        (mgr.running_sessions(), mgr.running_tasks()),
        (0, 0),
        "落定之后不再算在跑"
    );
}
