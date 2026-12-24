//! 会话的端到端场景测试：从一句话进入，到工具执行、压缩、收尾，横跨多个模块。
//!
//! mock provider 按脚本吐事件（文本 / 工具调用 / 错误），装配完整
//! SessionRegistry（内存 DB + mock 路由 + 真实工具集），从 start_chat 起步
//! 观察全链路：工具调用执行 → 结果回灌 → 收尾；超窗压缩重发；断流保全。
//! 这些路径横跨 loop / executor / context / provider 四域，单测无覆盖。

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use wem_agent::agent::catalog::Catalog;
use wem_agent::agent::catalog::snapshot::CatalogSnapshot;
use wem_agent::agent::events::AgentUpdate;

use wem_agent::agent::sessions::SessionRegistry;
use wem_agent::agent::sessions::session::RosterStatus;
use wem_agent::agent::sessions::settings::SessionSettings;
use wem_agent_core::model::{ModelApi, ModelApiError};
use wem_provider::EndpointConfig;

mod support;

use support::{MockProtocol, Step, mock_catalog, mock_catalog_with_windows};

// ─── 装配 ─────────────────────────────────────────────────────

/// 每份用例的会话表都落在自己的数据根里：建 hub 之前建一个 TempDir，绑到变量上
/// 活到用例结尾（会话还在落盘时目录没了，写进去的东西就没人收）
fn data_root() -> tempfile::TempDir {
    tempfile::tempdir().expect("系统临时目录不可用")
}

fn build_hub(provider: Arc<MockProtocol>, data_root: &Path) -> Arc<SessionRegistry> {
    build_hub_with_ctx(provider, None, data_root)
}

fn build_hub_with_ctx(
    provider: Arc<MockProtocol>,
    ctx: Option<u32>,
    data_root: &Path,
) -> Arc<SessionRegistry> {
    build_hub_with_limits(provider, ctx, Default::default(), data_root)
}

fn build_hub_with_limits(
    provider: Arc<MockProtocol>,
    ctx: Option<u32>,
    limits: wem_agent::agent::config::ContextLimits,
    data_root: &Path,
) -> Arc<SessionRegistry> {
    build_hub_with_models(
        provider,
        &["mock-1"],
        ctx,
        limits,
        Default::default(),
        data_root,
    )
}

/// 自定义模型清单的装配：models[0] 是默认模型（ctx = 每个模型声明的窗口）
fn build_hub_with_models(
    provider: Arc<MockProtocol>,
    models: &[&str],
    ctx: Option<u32>,
    limits: wem_agent::agent::config::ContextLimits,
    harness: wem_agent::agent::sessions::harness::HarnessConfigTable,
    data_root: &Path,
) -> Arc<SessionRegistry> {
    let registry = mock_catalog(provider, models, ctx);
    let db = wem_agent::repo::init_memory_db();
    let tools = wem_agent::agent::tools::ToolRegistry::new();
    Arc::new(SessionRegistry::with_db(
        db,
        CatalogSnapshot {
            catalog: registry,
            ..Default::default()
        },
        SessionSettings {
            context_limits: limits,
            harness,
            ..Default::default()
        },
        tools,
        data_root,
        &data_root.join("assistant"),
    ))
}

/// 带 harness 配置的装配：默认模型清单 mock-1 / mock-2
fn build_hub_with_harness(
    provider: Arc<MockProtocol>,
    harness: wem_agent::agent::sessions::harness::HarnessConfigTable,
    data_root: &Path,
) -> Arc<SessionRegistry> {
    build_hub_with_models(
        provider,
        &["mock-1", "mock-2"],
        None,
        Default::default(),
        harness,
        data_root,
    )
}

/// 两个 provider 各管一个模型：主 agent 走 mock-main、子 agent 走 mock-sub。
/// 两边同时在跑的场景（打断）必须各有一份脚本——共用一条队列时谁先调模型谁
/// 拿走下一步，「下一步该谁用」就不可判了
fn build_hub_with_two_providers(
    main_provider: Arc<MockProtocol>,
    sub_provider: Arc<MockProtocol>,
    harness: wem_agent::agent::sessions::harness::HarnessConfigTable,
    data_root: &Path,
) -> Arc<SessionRegistry> {
    build_hub_with_two_providers_and_db(main_provider, sub_provider, harness, data_root).0
}

/// 同上，连内存库一起交回：用例要直接查登记行，或往库里埋一处写故障
fn build_hub_with_two_providers_and_db(
    main_provider: Arc<MockProtocol>,
    sub_provider: Arc<MockProtocol>,
    harness: wem_agent::agent::sessions::harness::HarnessConfigTable,
    data_root: &Path,
) -> (Arc<SessionRegistry>, wem_db::Db) {
    let models = |id: &str| {
        vec![wem_agent::agent::catalog::ModelInfo {
            id: id.to_string(),
            capabilities: Some(wem_agent_core::model::ModelCapabilities {
                context_window: 200_000,
                max_output: 8_192,
                input: wem_agent_core::model::ModelInput {
                    text: true,
                    image: false,
                },
                thinking_levels: Vec::new(),
                cost: wem_agent_core::model::ModelCost::default(),
                tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
            }),
            thinking: None,
        }]
    };
    let main_info = wem_agent::agent::catalog::EndpointInfo {
        models: models("mock-main"),
        ..wem_agent::agent::catalog::EndpointInfo::blank("main")
    };
    let sub_info = wem_agent::agent::catalog::EndpointInfo {
        models: models("mock-sub"),
        ..wem_agent::agent::catalog::EndpointInfo::blank("sub")
    };
    // 两个端点各自一份配置：工厂按它分辨该交回哪个假模型
    let sub_config = EndpointConfig {
        base_url: "http://sub.invalid".to_string(),
        ..Default::default()
    };
    let registry = Catalog::from_endpoints_with(
        vec![
            (EndpointConfig::default(), main_info),
            (sub_config, sub_info),
        ],
        Arc::new(move |_, config: &EndpointConfig| {
            if config.base_url.is_empty() {
                main_provider.clone() as Arc<dyn ModelApi>
            } else {
                sub_provider.clone() as Arc<dyn ModelApi>
            }
        }),
    )
    .expect("装配测试用的模型登记表");
    let db = wem_agent::repo::init_memory_db();
    let tools = wem_agent::agent::tools::ToolRegistry::new();
    let hub = Arc::new(SessionRegistry::with_db(
        db.clone(),
        CatalogSnapshot {
            catalog: registry,
            ..Default::default()
        },
        SessionSettings {
            harness,
            ..Default::default()
        },
        tools,
        data_root,
        &data_root.join("assistant"),
    ));
    (hub, db)
}

/// 一套测试用的 harness 配置：换模型、设思考档、只读两个工具、加一句角色说明
fn reviewer_harness() -> wem_agent::agent::sessions::harness::HarnessConfigTable {
    harness_table(
        "reviewer",
        wem_agent::agent::sessions::harness::HarnessConfig {
            model: Some("mock-2".to_string()),
            thinking: Some(wem_agent_core::model::ThinkingLevel::High),
            tools: Some(vec!["read_file".to_string(), "grep".to_string()]),
            prompt: Some("只读评审：只看，不改。".to_string()),
            budget_tokens: Some(40_000),
        },
    )
}

fn harness_table(
    name: &str,
    config: wem_agent::agent::sessions::harness::HarnessConfig,
) -> wem_agent::agent::sessions::harness::HarnessConfigTable {
    wem_agent::agent::sessions::harness::HarnessConfigTable::new(std::collections::BTreeMap::from(
        [(name.to_string(), config)],
    ))
}

/// 一套 harness 配置的底子：五个字段都没写（= 全部沿用主 agent），用例按需改
fn blank_harness_config() -> wem_agent::agent::sessions::harness::HarnessConfig {
    wem_agent::agent::sessions::harness::HarnessConfig {
        model: None,
        thinking: None,
        tools: None,
        prompt: None,
        budget_tokens: None,
    }
}

/// 按名字选一份具名 harness 预设（spawn_agent 的 harness 参数那条路）
fn preset(name: &str) -> Option<wem_agent::agent::sessions::harness::HarnessSource> {
    Some(wem_agent::agent::sessions::harness::HarnessSource::Preset(
        name.to_string(),
    ))
}

/// 当场给一份内联 harness 配置（spawn_agent 的 config 参数那条路），没写的字段全沿用
fn inline(
    config: wem_agent::agent::sessions::harness::HarnessConfig,
) -> Option<wem_agent::agent::sessions::harness::HarnessSource> {
    Some(wem_agent::agent::sessions::harness::HarnessSource::Inline(
        config,
    ))
}

#[tokio::test]
async fn context_snapshots_use_main_and_sub_agent_limits() {
    let provider = Arc::new(MockProtocol::new(Vec::new()));
    let data_root = data_root();
    let hub = build_hub_with_limits(
        provider,
        Some(200_000),
        wem_agent::agent::config::ContextLimits {
            main_max_tokens: Some(120_000),
            sub_agent_max_tokens: Some(60_000),
        },
        data_root.path(),
    );
    let (_dir, dir) = work_dir();
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).expect("session");

    let main = session
        .context_view("main")
        .await
        .expect("main context snapshot");
    assert_eq!(main.report.budget_tokens, 120_000);

    let sub_id = session
        .spawn_sub_agent("inspect one file", None, Some("worker".into()), None)
        .await
        .expect("spawn sub agent");
    let sub = session
        .context_view(&sub_id)
        .await
        .expect("sub agent context snapshot");
    assert_eq!(sub.report.budget_tokens, 60_000);
}

/// 按 harness 配置派发的子 agent：模型、工具面、角色说明都来自那份配置
#[tokio::test]
async fn spawn_with_a_harness_config_installs_that_config_on_the_sub_agent() {
    let provider = Arc::new(MockProtocol::new(Vec::new()));
    let data_root = data_root();
    let hub = build_hub_with_harness(provider, reviewer_harness(), data_root.path());
    let (_dir, dir) = work_dir();
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).expect("session");

    let sub_id = session
        .spawn_sub_agent(
            "review the diff",
            None,
            Some("reviewer".into()),
            preset("reviewer"),
        )
        .await
        .expect("按 harness 配置派发");

    // 模型是配置写的那一个（主 agent 是 mock-1）
    let roster = session.roster().await;
    let sub = roster
        .sub_agents
        .iter()
        .find(|entry| entry.id == sub_id)
        .expect("子 agent 在名册里");
    assert_eq!(sub.model, "mock-2", "模型来自 harness 配置");
    assert_eq!(roster.main_agent.model, "mock-1", "主 agent 不受影响");
    // 思考档进会话级设置（不参与「只能更紧」；模型不支持照常夹取并进自检）
    assert_eq!(
        hub.agent_snapshot(&id, &sub_id, None, 1)
            .await
            .expect("子 agent 快照")
            .settings
            .thinking,
        Some(wem_agent_core::model::ThinkingLevel::High),
        "harness 的 thinking 落到子 agent 的设置"
    );

    // 工具面就是配置点名的那两个（回传通道照旧不受白名单裁剪）
    let view = session
        .context_view(&sub_id)
        .await
        .expect("子 agent 上下文");
    let mut declared: Vec<&str> = view
        .context
        .tool_set
        .defs()
        .iter()
        .map(|def| def.name.as_str())
        .collect();
    declared.sort_unstable();
    assert_eq!(declared, vec!["grep", "read_file", "send_to_main"]);

    // 角色说明接在身份段后面进 system；身份段还在（子 agent 得知道怎么主动发消息）
    assert!(
        view.context.system.contains("只读评审：只看，不改。"),
        "harness 配置的角色说明应进 system"
    );
    assert!(
        view.context.system.contains("send_to_main"),
        "身份段不能被 harness 配置顶掉"
    );
}

/// 名字写错不静默退回默认：错误里点名错的这个名字，并列出可用的那几份
#[tokio::test]
async fn spawn_with_an_unknown_harness_name_lists_the_available_ones() {
    let provider = Arc::new(MockProtocol::new(Vec::new()));
    let data_root = data_root();
    let hub = build_hub_with_harness(provider, reviewer_harness(), data_root.path());
    let (_dir, dir) = work_dir();
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).expect("session");

    let error = session
        .spawn_sub_agent("check one file", None, None, preset("reviewr"))
        .await
        .expect_err("不存在的 harness 配置必须拒");
    assert!(error.contains("reviewr"), "{error}");
    assert!(error.contains("reviewer"), "错误要列出可用的名字：{error}");
    assert!(
        session.roster().await.sub_agents.is_empty(),
        "拒了就不该造出成员"
    );
}

/// 收窄不许破：工具越出主 agent 的可用范围、子 agent 拿不到、预算比主宽，一律当场拒
#[tokio::test]
async fn spawn_rejects_a_harness_config_that_widens_the_main_agents_range() {
    let narrow = |tools: Vec<&str>, budget_tokens: Option<u64>| {
        harness_table(
            "wide",
            wem_agent::agent::sessions::harness::HarnessConfig {
                model: None,
                thinking: None,
                tools: Some(tools.into_iter().map(str::to_string).collect()),
                prompt: None,
                budget_tokens,
            },
        )
    };
    let (_dir, dir) = work_dir();
    let data_root = data_root();

    // 回传通道只给子 agent（主 agent 的可用范围里没有它）
    let provider = Arc::new(MockProtocol::new(Vec::new()));
    let hub = build_hub_with_harness(
        provider,
        narrow(vec!["send_to_main"], None),
        data_root.path(),
    );
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).expect("session");
    let error = session
        .spawn_sub_agent("t", None, None, preset("wide"))
        .await
        .expect_err("超出主 agent 可用范围必须拒");
    assert!(error.contains("send_to_main"), "{error}");
    assert!(error.contains("超出主 agent 的可用范围"), "{error}");

    // 派发与管理只属于主 agent：主能用，子拿不到——写进配置也不会生效，直接拒
    let provider = Arc::new(MockProtocol::new(Vec::new()));
    let hub = build_hub_with_harness(
        provider,
        narrow(vec!["spawn_agent"], None),
        data_root.path(),
    );
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).expect("session");
    let error = session
        .spawn_sub_agent("t", None, None, preset("wide"))
        .await
        .expect_err("子 agent 拿不到的工具必须拒");
    assert!(error.contains("spawn_agent"), "{error}");
    assert!(error.contains("子 agent 拿不到"), "{error}");

    // 预算：主 agent 一万，配置写四万——只能更紧，不能更宽
    let provider = Arc::new(MockProtocol::new(Vec::new()));
    let hub = build_hub_with_harness(
        provider,
        narrow(vec!["read_file"], Some(40_000)),
        data_root.path(),
    );
    let id = hub
        .create_session(wem_agent::agent::config::AgentRecord {
            settings: wem_agent::agent::config::SessionAgentSettings {
                model: "mock-1".to_string(),
                ..Default::default()
            },
            birth: wem_agent::agent::config::BirthRecord {
                working_dir: dir.clone(),
                budget_tokens: Some(10_000),
                ..Default::default()
            },
        })
        .expect("create session");
    let session = hub.get_session(&id).expect("session");
    let error = session
        .spawn_sub_agent("t", None, None, preset("wide"))
        .await
        .expect_err("预算超过主 agent 必须拒");
    assert!(error.contains("40000"), "{error}");
    assert!(error.contains("10000"), "{error}");
    assert!(
        session.roster().await.sub_agents.is_empty(),
        "三次拒都没造出成员"
    );
}

/// 按 harness 落下的名单与角色说明就是出生事实：派发出的子 agent 声明面就是定稿的
/// 名单（规范名、带回传通道），角色说明接在身份段后面进了 system
#[tokio::test]
async fn a_harness_dispatch_leaves_its_birth_facts_on_the_sub_agent() {
    let provider = Arc::new(MockProtocol::new(Vec::new()));
    let data_root = data_root();
    let hub = build_hub_with_harness(provider, reviewer_harness(), data_root.path());
    let (_dir, dir) = work_dir();
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent("review the diff", None, None, preset("reviewer"))
        .await
        .expect("按 harness 配置派发");

    let view = session
        .context_view(&sub_id)
        .await
        .expect("子 agent 上下文");
    let mut declared: Vec<&str> = view
        .context
        .tool_set
        .defs()
        .iter()
        .map(|def| def.name.as_str())
        .collect();
    declared.sort_unstable();
    assert_eq!(
        declared,
        vec!["grep", "read_file", "send_to_main"],
        "名单是定稿的那一份（规范名、带回传通道）"
    );
    assert!(
        view.context.system.contains("只读评审：只看，不改。"),
        "角色说明接在身份段后面进了 system"
    );
}

/// 内联 config：spawn_agent 当场给一份与具名预设同形状的配置，子 agent 真按它跑——
/// 模型落进它的设置，它的下一步解析就走在那个模型的端点上；思考档、工具名单与
/// 角色说明和具名预设落在同一处
#[tokio::test(flavor = "multi_thread")]
async fn spawn_with_an_inline_config_installs_it_on_the_sub_agent() {
    use wem_agent::agent::config::ThinkingLayer;

    let TwoModelRig {
        hub,
        id,
        mut events,
        main_provider: _main_provider,
        sub_provider,
        _data_root,
        _work_dir,
    } = two_model_session(
        vec![
            Step::ToolCall {
                name: "spawn_agent".into(),
                args: serde_json::json!({
                    "task": "review the diff",
                    "name": "reviewer",
                    "config": {
                        "model": "mock-sub",
                        "thinking": "high",
                        "tools": ["read_file", "grep"],
                        "prompt": "只读评审：只看，不改。",
                        "budget_tokens": 40_000
                    }
                }),
            },
            Step::Text("派出去了".into()),
        ],
        vec![Step::Text("看完了".into())],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    hub.start_chat_stream(&id, "派个评审".into(), None, None, Vec::new())
        .await
        .expect("主 agent 起轮");
    let results = collect_until_settled(&mut events, |update| match update {
        AgentUpdate::ToolCallEnd { is_error, .. } => Some(is_error),
        _ => None,
    })
    .await;
    assert_eq!(results.len(), 1, "{results:?}");
    assert!(!results[0], "按内联 config 派发应成功");

    let sub_id = first_sub_agent_id(&session).await;
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle
    );
    // 子 agent 只跑了一步，那一步落在 config 点名的模型的端点上（主 agent 在另一个端点）
    assert_eq!(
        sub_provider.call_count(),
        1,
        "子 agent 的下一步解析用的是 config 给的模型"
    );

    let roster = session.roster().await;
    assert_eq!(
        roster.sub_agents[0].model, "mock-sub",
        "模型来自内联 config"
    );
    assert_eq!(roster.main_agent.model, "mock-main", "主 agent 不受影响");
    assert_eq!(
        hub.agent_snapshot(&id, &sub_id, None, 1)
            .await
            .expect("子 agent 快照")
            .settings
            .thinking,
        Some(wem_agent_core::model::ThinkingLevel::High),
        "thinking 落到子 agent 的设置"
    );
    assert_eq!(
        roster.sub_agents[0].thinking.layer,
        ThinkingLayer::Session,
        "名册的思考档来自子 agent 自己的设置"
    );

    let view = session
        .context_view(&sub_id)
        .await
        .expect("子 agent 上下文");
    let mut declared: Vec<&str> = view
        .context
        .tool_set
        .defs()
        .iter()
        .map(|def| def.name.as_str())
        .collect();
    declared.sort_unstable();
    assert_eq!(
        declared,
        vec!["grep", "read_file", "send_to_main"],
        "工具面就是 config 点名的那两个（回传通道照旧不受白名单裁剪）"
    );
    assert!(
        view.context.system.contains("只读评审：只看，不改。"),
        "config 的角色说明应进 system"
    );
}

/// 内联 config 走具名预设同一套校验：模型没注册、工具越出主 agent 的可用范围、子 agent
/// 拿不到的工具、预算写 0、预算比主 agent 宽，各自当场拒，点名是哪一项、出在 config
/// 这一份；拒了就不造出成员
#[tokio::test]
async fn spawn_rejects_an_inline_config_that_widens_the_main_agents_range() {
    use wem_agent::agent::sessions::harness::HarnessConfig;

    let provider = Arc::new(MockProtocol::new(Vec::new()));
    let data_root = data_root();
    let hub = build_hub_with_models(
        provider.clone(),
        &["mock-1", "mock-2"],
        None,
        Default::default(),
        Default::default(),
        data_root.path(),
    );
    let (_dir, dir) = work_dir();
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).expect("session");

    for (config, expected) in [
        (
            HarnessConfig {
                model: Some("ghost-model".into()),
                ..blank_harness_config()
            },
            vec!["ghost-model", "mock-1"],
        ),
        (
            HarnessConfig {
                tools: Some(vec!["send_to_main".into()]),
                ..blank_harness_config()
            },
            vec!["send_to_main", "超出主 agent 的可用范围"],
        ),
        (
            HarnessConfig {
                tools: Some(vec!["spawn_agent".into()]),
                ..blank_harness_config()
            },
            vec!["spawn_agent", "子 agent 拿不到"],
        ),
        (
            HarnessConfig {
                budget_tokens: Some(0),
                ..blank_harness_config()
            },
            vec!["budget_tokens=0"],
        ),
    ] {
        let error = session
            .spawn_sub_agent("t", None, None, inline(config))
            .await
            .expect_err("越界的内联 config 必须拒");
        for expected in expected {
            assert!(error.contains(expected), "要点名「{expected}」：{error}");
        }
        assert!(
            error.contains("「config」"),
            "报错要说清出在内联 config 这一份：{error}"
        );
    }
    assert!(
        session.roster().await.sub_agents.is_empty(),
        "四次拒都没造出成员"
    );

    // 预算：主 agent 一万，config 写四万——只能更紧，不能更宽
    let id = hub
        .create_session(wem_agent::agent::config::AgentRecord {
            settings: wem_agent::agent::config::SessionAgentSettings {
                model: "mock-1".to_string(),
                ..Default::default()
            },
            birth: wem_agent::agent::config::BirthRecord {
                working_dir: dir.clone(),
                budget_tokens: Some(10_000),
                ..Default::default()
            },
        })
        .expect("create session");
    let session = hub.get_session(&id).expect("session");
    let error = session
        .spawn_sub_agent(
            "t",
            None,
            None,
            inline(HarnessConfig {
                budget_tokens: Some(40_000),
                ..blank_harness_config()
            }),
        )
        .await
        .expect_err("预算超过主 agent 必须拒");
    assert!(
        error.contains("40000") && error.contains("10000"),
        "两边的预算都要点名：{error}"
    );
    assert!(
        session.roster().await.sub_agents.is_empty(),
        "五次拒都没造出成员"
    );
    assert_eq!(provider.call_count(), 0, "没有成员出生，模型一次都不该被调");
}

/// harness 与 config 同时给：参数错当场退回，不造出成员——两处同形状的配置说不清
/// 哪一份该赢
#[tokio::test(flavor = "multi_thread")]
async fn spawn_with_both_a_harness_name_and_an_inline_config_is_refused() {
    let TwoModelRig {
        hub,
        id,
        mut events,
        main_provider: _main_provider,
        sub_provider,
        _data_root,
        _work_dir,
    } = two_model_session(
        vec![
            Step::ToolCall {
                name: "spawn_agent".into(),
                args: serde_json::json!({
                    "task": "review the diff",
                    "harness": "worker-harness",
                    "config": { "model": "mock-sub" }
                }),
            },
            Step::Text("换一个再来".into()),
        ],
        Vec::new(),
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    hub.start_chat_stream(&id, "派个评审".into(), None, None, Vec::new())
        .await
        .expect("主 agent 起轮");
    let results = tool_results_until_settled(&mut events).await;
    assert_eq!(results.len(), 1, "{results:?}");
    let (is_error, result) = results
        .into_iter()
        .next()
        .expect("主 agent 应调过 spawn_agent");
    assert!(is_error, "两个参数同时给是参数错：{result}");
    assert!(
        result.contains("harness") && result.contains("config") && result.contains("只能给一个"),
        "错误要点名两个参数：{result}"
    );
    assert!(
        session.roster().await.sub_agents.is_empty(),
        "拒了就不该造出成员"
    );
    assert_eq!(
        sub_provider.call_count(),
        0,
        "子 agent 没出生，它的模型一次都不该被调"
    );
}

/// 子 agent 换模型（额度耗尽时的救火通道）：按名字寻址切它自己的 config，
/// 主 agent 不受影响；roster 的 model 列显示实际生效的模型名；未注册的模型
/// 与不存在的 agent 都当场拒绝
#[tokio::test]
async fn set_agent_model_switches_one_sub_agent_and_roster_follows() {
    let provider = Arc::new(MockProtocol::new(Vec::new()));
    let data_root = data_root();
    let hub = build_hub_with_models(
        provider,
        &["mock-1", "mock-2"],
        None,
        Default::default(),
        Default::default(),
        data_root.path(),
    );
    let (_dir, dir) = work_dir();
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).expect("session");
    session
        .spawn_sub_agent("check one file", None, Some("worker".into()), None)
        .await
        .expect("spawn sub agent");

    // 出生时继承会话配置：两行都是 mock-1（生效模型名已收敛，不是空串）
    let before = session.roster().await;
    assert_eq!(before.main_agent.model, "mock-1");
    assert_eq!(before.sub_agents[0].model, "mock-1");

    session
        .set_agent_model(Some("worker"), "mock-2".into())
        .await
        .expect("切子 agent 模型");
    let after = session.roster().await;
    assert_eq!(after.sub_agents[0].model, "mock-2", "子 agent 行跟着换");
    assert_eq!(after.main_agent.model, "mock-1", "主 agent 不受影响");

    // 未注册的模型不落配置（否则之后每轮都是「模型未注册」的失败轮）
    assert!(
        session
            .set_agent_model(Some("worker"), "ghost-model".into())
            .await
            .is_err()
    );
    assert!(
        session
            .set_agent_model(Some("nobody"), "mock-2".into())
            .await
            .is_err(),
        "找不到的 agent 要报错，而不是静默改成主 agent"
    );

    // 缺省 = 主 agent
    session
        .set_agent_model(None, "mock-2".into())
        .await
        .expect("主 agent 模型");
    assert_eq!(session.roster().await.main_agent.model, "mock-2");
}

/// 切到小窗口模型：空闲时没有一轮在跑，上下文变化也要立刻广播（ContextChanged
/// 只带代数不带数字）——订阅方按它去查报告，拿到的预算已按新窗口算，界面的
/// ctx% 否则要等下一轮才换分母
#[tokio::test]
async fn switching_to_a_smaller_model_announces_the_new_context_budget_at_once() {
    let provider = Arc::new(MockProtocol::new(Vec::new()));
    let data_root = data_root();
    let hub = Arc::new(SessionRegistry::with_db(
        wem_agent::repo::init_memory_db(),
        CatalogSnapshot {
            catalog: mock_catalog_with_windows(provider, &[("big", 200_000), ("small", 32_000)]),
            ..Default::default()
        },
        Default::default(),
        wem_agent::agent::tools::ToolRegistry::new(),
        data_root.path(),
        &data_root.path().join("assistant"),
    ));
    let (_dir, dir) = work_dir();
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);

    hub.set_session_model(&id, None, "small".into())
        .await
        .expect("切到小窗口模型");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut changed = false;
    while let Some(remaining) = deadline.checked_duration_since(tokio::time::Instant::now()) {
        let Ok(event) = tokio::time::timeout(remaining, events.recv()).await else {
            break;
        };
        if let AgentUpdate::ContextChanged { .. } = event.expect("事件流没关").update {
            changed = true;
            break;
        }
    }
    assert!(
        changed,
        "切换落地后立刻广播一条 ContextChanged（订阅方按它查报告）"
    );
    let report = hub
        .agent_context_report(&id, "main")
        .await
        .expect("会话在")
        .expect("主 agent 的上下文报告");
    assert_eq!(report.budget_tokens, 32_000, "报告里的预算按新窗口算");
}

/// agent_configure 改一个正在跑的子 agent 的模型与思考档：正在跑的那一步照旧按旧模型
/// 跑完，下一步的模型调用才落在新的模型上（当前步跑完才切）；名册的模型与思考档两栏
/// 在改完的这一刻就跟着变
#[tokio::test(flavor = "multi_thread")]
async fn agent_configure_switches_a_running_sub_agent_from_its_next_step() {
    use wem_agent::agent::config::ThinkingLayer;
    use wem_agent_core::model::ThinkingLevel;

    let TwoModelRig {
        hub,
        id,
        mut events,
        main_provider: _main_provider,
        sub_provider,
        _data_root,
        _work_dir,
    } = two_model_session(
        vec![
            Step::ToolCall {
                name: "agent_configure".into(),
                args: serde_json::json!({
                    "target": "worker",
                    "model": "mock-main",
                    "thinking": "high"
                }),
            },
            Step::Text("换好了".into()),
        ],
        vec![
            // 第一步卡在闸门上：它正跑着的时候主 agent 来改设置
            Step::HeldToolCall {
                name: "source_list".into(),
                args: serde_json::json!({}),
            },
            Step::Text("换过模型之后的这一步".into()),
        ],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件小事",
            None,
            Some("worker".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");
    let mut sub_events = hub
        .subscribe_agent_events(&id, &sub_id)
        .await
        .expect("sub agent event stream");
    // 第一步的模型调用已经发出、卡在闸门上：这一步正在跑
    wait_for_calls(&sub_provider, 1, "子 agent 的第一步没发出去").await;

    hub.start_chat_stream(&id, "给 worker 换个模型".into(), None, None, Vec::new())
        .await
        .expect("主 agent 起轮");
    let results = tool_results_until_settled(&mut events).await;
    assert_eq!(results.len(), 1, "{results:?}");
    assert!(
        !results[0].0,
        "agent_configure 应执行成功：{}",
        results[0].1
    );

    // 名册在改完的这一刻就跟着变，不等下一轮
    let roster = session.roster().await;
    let row = &roster.sub_agents[0];
    assert_eq!(row.model, "mock-main", "名册的模型栏跟随");
    assert_eq!(row.thinking.requested, ThinkingLevel::High);
    assert_eq!(row.thinking.layer, ThinkingLayer::Session);

    // 放行第一步：它照旧按旧模型跑完；下一步的模型调用才落在新的模型上
    sub_provider.release_held_step();
    let models = collect_until_settled(&mut sub_events, |update| match update {
        AgentUpdate::UsageReported { model, .. } => Some(model),
        _ => None,
    })
    .await;
    assert_eq!(
        models,
        ["mock-sub", "mock-main"],
        "正在跑的那一步用旧模型，下一步用新模型"
    );
    assert_eq!(
        sub_provider.call_count(),
        1,
        "旧模型的端点在换过之后一次都没再被调"
    );
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle
    );
}

/// agent_configure 的四种拒绝，错误都点名：什么都不给、目标不存在、目标写的是主 agent、
/// 模型没注册；谁的设置都没被改
#[tokio::test(flavor = "multi_thread")]
async fn agent_configure_refuses_calls_that_change_nothing_or_name_the_wrong_target() {
    let configure = |args: serde_json::Value| Step::ToolCall {
        name: "agent_configure".into(),
        args,
    };
    let TwoModelRig {
        hub,
        id,
        mut events,
        main_provider: _main_provider,
        sub_provider,
        _data_root,
        _work_dir,
    } = two_model_session(
        vec![
            configure(serde_json::json!({ "target": "worker" })),
            configure(serde_json::json!({ "target": "nobody", "model": "mock-main" })),
            configure(serde_json::json!({ "target": "main", "model": "mock-main" })),
            Step::Text("都没改成".into()),
            // 连续失败保护数到 4 就停轮：第四种拒放到下一轮
            configure(serde_json::json!({ "target": "worker", "model": "ghost-model" })),
            Step::Text("这个也没改成".into()),
        ],
        // 子 agent 的第一步卡在闸门上：主 agent 跑完这些调用之前它不会回待机，
        // 回待机的通知也就不会抢在前面把主 agent 叫起来
        vec![Step::HeldToolCall {
            name: "source_list".into(),
            args: serde_json::json!({}),
        }],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件小事",
            None,
            Some("worker".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");
    wait_for_calls(&sub_provider, 1, "子 agent 的第一步没发出去").await;

    hub.start_chat_stream(&id, "改几个设置".into(), None, None, Vec::new())
        .await
        .expect("主 agent 起轮");
    let mut results = tool_results_until_settled(&mut events).await;
    hub.start_chat_stream(&id, "再改一个".into(), None, None, Vec::new())
        .await
        .expect("主 agent 第二次起轮");
    results.extend(tool_results_until_settled(&mut events).await);
    sub_provider.release_held_step();

    assert_eq!(results.len(), 4, "{results:?}");
    for (index, expected) in ["至少给", "nobody", "只能改子 agent", "ghost-model"]
        .into_iter()
        .enumerate()
    {
        assert!(
            results[index].0,
            "第 {index} 次应被拒：{:?}",
            results[index]
        );
        assert!(
            results[index].1.contains(expected),
            "第 {index} 次要点名「{expected}」：{:?}",
            results[index]
        );
    }

    let roster = session.roster().await;
    assert_eq!(
        roster.sub_agents[0].model, "mock-sub",
        "子 agent 的设置没被改"
    );
    assert_eq!(
        roster.main_agent.model, "mock-main",
        "主 agent 的设置没被改"
    );
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle,
        "放行后它照旧收尾"
    );
}

/// agent_configure 只属于主 agent：子 agent 的出生名单里没有它，子 agent 调它拿到的是
/// 「没有这个工具」的拒绝结果，自己的模型没被改
#[tokio::test(flavor = "multi_thread")]
async fn a_sub_agent_cannot_call_agent_configure() {
    let TwoModelRig {
        hub,
        id,
        events: _events,
        main_provider: _main_provider,
        sub_provider,
        _data_root,
        _work_dir,
    } = two_model_session(
        Vec::new(),
        vec![
            Step::ToolCall {
                name: "agent_configure".into(),
                args: serde_json::json!({ "target": "worker", "model": "mock-main" }),
            },
            Step::Text("没改成".into()),
        ],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件小事",
            None,
            Some("worker".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle
    );

    let results = recorded_tool_results(&session, &sub_id).await;
    assert_eq!(results.len(), 1, "{results:?}");
    assert!(
        results[0].0,
        "子 agent 调 agent_configure 应被拒：{}",
        results[0].1
    );
    assert!(
        results[0].1.contains("agent_configure"),
        "拒绝要点名它想调的工具：{}",
        results[0].1
    );
    assert_eq!(
        session.roster().await.sub_agents[0].model,
        "mock-sub",
        "子 agent 的模型没被改"
    );
    assert_eq!(
        sub_provider.call_count(),
        2,
        "子 agent 照旧在自己的模型上跑完两步"
    );
}

/// 休眠的子 agent 照样改得了：设置写进它的登记行，唤醒重建运行时读的就是这一份——
/// 接着干的那一轮已经在新模型上
#[tokio::test(flavor = "multi_thread")]
async fn agent_configure_reaches_a_hibernated_sub_agent_through_its_registration_row() {
    use wem_agent::agent::config::ThinkingLayer;
    use wem_agent_core::model::ThinkingLevel;

    let TwoModelRig {
        hub,
        id,
        events: _events,
        main_provider: _main_provider,
        sub_provider,
        _data_root,
        _work_dir,
    } = two_model_session(Vec::new(), vec![Step::Text("第一轮干完了".into())]).await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件小事",
            None,
            Some("worker".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle
    );
    // 空闲超时设成 0：它立刻符合休眠条件，运行时被换出内存
    session.hibernate_idle_sub_agents(Duration::ZERO).await;
    assert_eq!(
        session.roster().await.sub_agents[0].status,
        RosterStatus::Hibernated
    );
    let mut sub_events = hub
        .subscribe_agent_events(&id, &sub_id)
        .await
        .expect("休眠成员的事件流仍在");

    session
        .configure_sub_agent(
            "worker",
            Some("mock-main".into()),
            Some(ThinkingLevel::High),
        )
        .await
        .expect("改休眠成员的设置");
    let row = &session.roster().await.sub_agents[0];
    assert_eq!(row.model, "mock-main", "名册的模型栏跟随");
    assert_eq!(row.thinking.layer, ThinkingLayer::Session);

    // 唤醒重建运行时读的是登记行：接着干的这一轮已经在新模型上
    session
        .send_to_sub_agent(&sub_id, "接着干")
        .await
        .expect("唤醒休眠成员");
    let models = collect_until_settled(&mut sub_events, |update| match update {
        AgentUpdate::UsageReported { model, .. } => Some(model),
        _ => None,
    })
    .await;
    assert_eq!(models, ["mock-main"], "唤醒后的第一步按登记行里的设置解析");
    assert_eq!(
        sub_provider.call_count(),
        1,
        "旧模型的端点只有休眠前那一轮那一次"
    );
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle
    );
}

/// 模型与思考档一次写下：设置表、登记行、名册三处是同一份，换模型的额度广播只有一次
#[tokio::test(flavor = "multi_thread")]
async fn agent_configure_writes_model_and_thinking_in_one_step() {
    use wem_agent::agent::config::ThinkingLayer;
    use wem_agent_core::model::ThinkingLevel;

    let (
        TwoModelRig {
            hub,
            id,
            events: _events,
            main_provider: _main_provider,
            sub_provider,
            _data_root,
            _work_dir,
        },
        db,
    ) = two_model_session_with_db(Vec::new(), vec![Step::Text("好".into())]).await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件小事",
            None,
            Some("worker".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle
    );
    let mut sub_events = hub
        .subscribe_agent_events(&id, &sub_id)
        .await
        .expect("成员的事件流");

    session
        .configure_sub_agent(
            "worker",
            Some("mock-main".into()),
            Some(ThinkingLevel::High),
        )
        .await
        .expect("一步改两项");

    let row = &session.roster().await.sub_agents[0];
    assert_eq!(row.model, "mock-main", "名册读的是活设置表");
    assert_eq!(
        (row.thinking.requested, row.thinking.layer),
        (ThinkingLevel::High, ThinkingLayer::Session)
    );
    let record = registered_record(&db, &sub_id);
    assert_eq!(record.settings.model, "mock-main", "登记行与设置表同一份");
    assert_eq!(record.settings.thinking, Some(ThinkingLevel::High));
    assert_eq!(
        context_changes_until(&mut sub_events, Duration::from_millis(300)).await,
        1,
        "换了模型推进一次额度，两项合一次写也只广播一次"
    );
    assert_eq!(sub_provider.call_count(), 1, "改设置不起轮");
}

/// 第二项写不进库时第一项也不能生效：登记行、设置表、名册都停在改前，额度不广播。
/// 故障埋在库里——带 high 思考档的登记行一律拒写；分两步写时第一步能过、第二步被拒，
/// 模型就单独生效了
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_thinking_write_leaves_the_model_untouched_and_broadcasts_nothing() {
    use wem_agent_core::model::ThinkingLevel;

    let (
        TwoModelRig {
            hub,
            id,
            events: _events,
            main_provider: _main_provider,
            sub_provider: _sub_provider,
            _data_root,
            _work_dir,
        },
        db,
    ) = two_model_session_with_db(Vec::new(), vec![Step::Text("好".into())]).await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件小事",
            None,
            Some("worker".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle
    );
    let mut sub_events = hub
        .subscribe_agent_events(&id, &sub_id)
        .await
        .expect("成员的事件流");
    db.with_connection(|conn| {
        conn.execute_batch(
            "CREATE TRIGGER refuse_high_thinking BEFORE UPDATE OF config ON agents
             WHEN NEW.config LIKE '%\"thinking\":\"high\"%'
             BEGIN SELECT RAISE(ABORT, 'thinking refused'); END",
        )
        .expect("埋一处写故障");
    });

    let error = session
        .configure_sub_agent(
            "worker",
            Some("mock-main".into()),
            Some(ThinkingLevel::High),
        )
        .await
        .expect_err("思考档写不进库，整次都要报错");
    assert!(error.contains("thinking refused"), "{error}");

    let row = &session.roster().await.sub_agents[0];
    assert_eq!(
        row.model, "mock-sub",
        "思考档没写成，模型也不能单独生效（设置表）"
    );
    let record = registered_record(&db, &sub_id);
    assert_eq!(record.settings.model, "mock-sub", "登记行同样没动");
    assert_eq!(record.settings.thinking, None);
    assert_eq!(
        context_changes_until(&mut sub_events, Duration::from_millis(300)).await,
        0,
        "整次失败就没有新额度可广播"
    );
}

/// 一个成员的登记行（agents.config 那段 JSON 解回 AgentRecord）
fn registered_record(db: &wem_db::Db, agent_id: &str) -> wem_agent::agent::config::AgentRecord {
    let config = db.with_connection(|conn| {
        conn.query_row(
            "SELECT config FROM agents WHERE id = ?1",
            [agent_id],
            |row| row.get::<_, String>(0),
        )
        .expect("登记行在")
    });
    serde_json::from_str(&config).expect("登记行是 AgentRecord 的 JSON")
}

/// 在上限内数成员流上的 ContextChanged 条数（等满上限：没有第二条也是结论）
async fn context_changes_until(
    events: &mut tokio::sync::broadcast::Receiver<
        wem_agent::agent::events::event_stream::SequencedUpdate,
    >,
    limit: Duration,
) -> usize {
    let deadline = tokio::time::Instant::now() + limit;
    let mut changes = 0;
    while let Ok(Ok(event)) = tokio::time::timeout_at(deadline, events.recv()).await {
        if matches!(event.update, AgentUpdate::ContextChanged { .. }) {
            changes += 1;
        }
    }
    changes
}

#[tokio::test]
async fn sub_agent_sends_complete_report_through_send_to_main() {
    let report = format!(
        "COMPLETE SUB REPORT\n{}",
        "all details remain intact ".repeat(1_000)
    );
    let TwoModelRig {
        hub,
        id,
        mut events,
        main_provider,
        sub_provider: _,
        _data_root,
        _work_dir,
    } = two_model_session(
        vec![
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
        ],
        vec![
            Step::ToolCall {
                name: "send_to_main".into(),
                args: serde_json::json!({"message": report.clone()}),
            },
            Step::Text("done".into()),
        ],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "inspect and report",
            None,
            Some("reporter".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");

    // 主动发的报告经队列注入主 agent，结束后再收到回待机状态通知。到达信号是
    // InputQueued（排队区/消息投影的唯一显示路）——SystemNotice 里再出现汇报
    // 内容就是双显回归
    let mut texts: Vec<String> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline && texts.len() < 2 {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        let event = event.expect("event channel open");
        match event.update {
            wem_agent::agent::events::AgentUpdate::SystemNotice { text } => {
                assert!(!text.contains(&report), "汇报不应再经 SystemNotice 双显");
                assert!(
                    !text.contains("完成，转入待机"),
                    "no synthetic completion notice"
                );
            }
            wem_agent::agent::events::AgentUpdate::InputQueued { text, origin, .. }
                if origin.kind == "sub_agent" =>
            {
                texts.push(text);
            }
            _ => {}
        }
    }
    let report_at = texts
        .iter()
        .position(|text| text.contains(&report))
        .unwrap_or_else(|| panic!("主 agent 应收到主动发来的报告：{texts:?}"));
    let standby_at = texts
        .iter()
        .position(|text| text.contains("已回待机"))
        .unwrap_or_else(|| panic!("主 agent 应在结束后收到回待机通知：{texts:?}"));
    assert!(
        report_at < standby_at,
        "先收到主动发的报告，结束后再收到状态通知：{texts:?}"
    );
    assert!(
        !texts[standby_at].contains(&report),
        "状态通知只报状态，不带消息内容：{:?}",
        texts[standby_at]
    );
    wait_for_calls(&main_provider, 1, "通知应叫醒主 agent").await;
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle,
        "子 agent 应正常收尾回待机"
    );
}

/// 子 agent 正常干完、没调 send_to_main：主 agent 仍收到「已回待机」并被叫醒，
/// 结果摘要在名册里（agent_list 读它），状态通知不带正文
#[tokio::test(flavor = "multi_thread")]
async fn a_finished_sub_agent_reports_standby_and_wakes_main() {
    let TwoModelRig {
        hub,
        id,
        mut events,
        main_provider,
        sub_provider: _,
        _data_root,
        _work_dir,
    } = two_model_session(
        vec![
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
        ],
        vec![Step::Text("子 agent 的答复正文".into())],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件小事",
            None,
            Some("worker".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");

    let mut standby_text = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline && standby_text.is_none() {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        if let wem_agent::agent::events::AgentUpdate::InputQueued { text, origin, .. } =
            event.expect("event channel open").update
            && origin.kind == "sub_agent"
            && text.contains("已回待机")
        {
            standby_text = Some(text);
        }
    }
    let standby_text = standby_text.expect("主 agent 应收到「已回待机」");
    assert!(
        !standby_text.contains("子 agent 的答复正文"),
        "状态通知不带正文（摘要只在名册里）：{standby_text}"
    );
    wait_for_calls(&main_provider, 1, "状态通知应叫醒主 agent").await;
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle
    );
    let roster = session.roster().await;
    let row = roster
        .sub_agents
        .iter()
        .find(|entry| entry.id == sub_id)
        .expect("成员在名册里");
    assert!(
        row.summary.contains("子 agent 的答复正文"),
        "结果摘要写进名册行：{}",
        row.summary
    );
}

/// 释放子 agent：主 agent 收到「已被释放」状态通知（不带载荷）
#[tokio::test(flavor = "multi_thread")]
async fn releasing_a_sub_agent_reports_released_without_a_payload() {
    let TwoModelRig {
        hub,
        id,
        mut events,
        main_provider,
        sub_provider: _,
        _data_root,
        _work_dir,
    } = two_model_session(
        vec![
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
        ],
        vec![Step::Text("子 agent 的答复正文".into())],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件小事",
            None,
            Some("worker".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle
    );
    wait_for_calls(&main_provider, 1, "回待机通知应叫醒主 agent").await;
    session
        .release_sub_agent(&sub_id)
        .await
        .expect("释放子 agent");

    let mut released_text = None;
    let mut texts = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline && released_text.is_none() {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        if let wem_agent::agent::events::AgentUpdate::InputQueued { text, origin, .. } =
            event.expect("event channel open").update
            && origin.kind == "sub_agent"
        {
            if text.contains("已被主 agent 释放") {
                released_text = Some(text.clone());
            }
            texts.push(text);
        }
    }
    let released_text =
        released_text.unwrap_or_else(|| panic!("主 agent 应收到释放通知：{texts:?}"));
    assert!(
        !released_text.contains("子 agent 的答复正文"),
        "释放通知只报状态，不带载荷：{released_text}"
    );
    wait_for_calls(&main_provider, 2, "释放通知应叫醒主 agent").await;
}

/// 回归：派发方点名的工具写的是改名前的旧名（file_read），子 agent 出生时
/// 名单按注册表的规范名落。修复前求交按字面比较，旧名对不上规范名被静默剔除，
/// 子 agent 拿不到读文件工具——实测八个子 agent 里五个因此绕过 apply_patch
/// 的读前守卫，改用 shell 直接改文件。
/// 这里走完整链路验证：真读一个文件，工具结果不是错误。
#[tokio::test]
async fn sub_agent_with_stale_allowlist_can_actually_read_files() {
    let (_dir, dir) = work_dir();
    std::fs::write(dir.join("probe.txt"), "PROBE-CONTENT\n").expect("probe file");
    let provider = Arc::new(MockProtocol::new(vec![
        Step::ToolCall {
            name: "read_file".into(),
            args: serde_json::json!({"files": [{"path": "probe.txt"}]}),
        },
        Step::ToolCall {
            name: "send_to_main".into(),
            args: serde_json::json!({"message": "read ok"}),
        },
    ]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    // 派发方点名：改名前的写法
    let id = hub
        .create_session(wem_agent::agent::config::AgentRecord {
            settings: wem_agent::agent::config::SessionAgentSettings {
                model: "mock-1".to_string(),
                ..Default::default()
            },
            birth: wem_agent::agent::config::BirthRecord {
                working_dir: dir.clone(),
                ..Default::default()
            },
        })
        .expect("create session");
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "read the probe file",
            Some(vec!["file_read".to_string()]),
            None,
            None,
        )
        .await
        .expect("spawn sub agent");
    // 工具调用事件走该 agent 自己的流（订阅哪个 agent 就只收哪个），
    // 不能订会话主流——子 agent 的事件不进主 agent 的频道
    let mut events = hub
        .subscribe_agent_events(&id, &sub_id)
        .await
        .expect("sub agent event stream");

    // 读文件成功 = 该工具的调用结果不标红；工具不存在时执行器回错误结果
    let mut read_ok = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while tokio::time::Instant::now() < deadline {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        if let wem_agent::agent::events::AgentUpdate::ToolCallEnd { is_error, .. } =
            event.expect("event channel open").update
        {
            assert!(!is_error, "旧白名单下 read_file 应可执行，而不是回错误结果");
            read_ok = true;
            break;
        }
    }
    assert!(read_ok, "子 agent 应该真的执行了一次工具调用");
}

/// 子 agent run 半途失败（断流）：主 agent 收到「这一轮失败」状态通知，
/// 不带原因与输出（原因与摘要写进名册）
#[tokio::test]
async fn failed_sub_agent_notifies_main() {
    let provider = Arc::new(MockProtocol::new(vec![Step::BrokenStream(
        "干了一半".into(),
    )]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let (_dir, dir) = work_dir();
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    let session = hub.get_session(&id).expect("session");
    session
        .spawn_sub_agent("review the repo", None, Some("评审".into()), None)
        .await
        .expect("spawn sub agent");
    // 名字是寻址键：撞上主 agent 的 id 时，造人路径直接拒（不留同名影子）
    let error = session
        .spawn_sub_agent("shadow", None, Some("main".into()), None)
        .await
        .expect_err("名字不能撞主 agent");
    assert!(error.contains("主 agent"), "{error}");

    let mut saw_failure_notice = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        let event = event.expect("event channel open");
        match event.update {
            wem_agent::agent::events::AgentUpdate::InputQueued { text, origin, .. }
                if origin.kind == "sub_agent" && text.contains("这一轮失败") =>
            {
                assert!(
                    !text.contains("已保留") && !text.contains("干了一半"),
                    "失败通知只报状态，不带原因与输出：{text}"
                );
                saw_failure_notice = true;
                break;
            }
            _ => {}
        }
    }
    assert!(saw_failure_notice, "失败应经通知路送达主 agent");
}

/// 主 agent 打断正在跑的子 agent（`stop_sub_agent`）：那一轮停下、它落回空闲、
/// 上下文与人都在（`send_to_sub_agent` 照样能派活），主 agent 收到一条「已被打断」
/// 的状态通知
#[tokio::test(flavor = "multi_thread")]
async fn parent_stops_a_running_sub_agent_and_it_stays_usable() {
    use wem_agent::agent::runtime::AgentRunState;
    // 主、子各一份脚本（各走各的 model）
    let main_provider = Arc::new(MockProtocol::new(vec![
        // 主 agent 调 stop_sub_agent 打断它（按名字寻址）
        Step::ToolCall {
            name: "stop_sub_agent".into(),
            args: serde_json::json!({ "target": "worker" }),
        },
        Step::Text("已打断".into()),
        // 通知把主 agent 再叫起来时的收尾（多给两步，别让脚本见底）
        Step::Text("知道了".into()),
        Step::Text("知道了".into()),
    ]));
    let sub_provider = Arc::new(MockProtocol::new(vec![
        // 子 agent 的第一轮跑得久：留出「正在跑」的窗口（30 秒睡不完就只能是被打断）
        Step::Sleep(Duration::from_secs(30), "不会跑完的回复".into()),
        // 打断后再派活：这一轮正常回报
        Step::ToolCall {
            name: "send_to_main".into(),
            args: serde_json::json!({ "message": "第二轮干完了" }),
        },
        Step::Text("收工".into()),
    ]));
    let harness = harness_table(
        "slow-worker",
        wem_agent::agent::sessions::harness::HarnessConfig {
            model: Some("mock-sub".to_string()),
            thinking: None,
            tools: None,
            prompt: None,
            budget_tokens: None,
        },
    );
    let data_root = data_root();
    let hub = build_hub_with_two_providers(
        main_provider.clone(),
        sub_provider.clone(),
        harness,
        data_root.path(),
    );
    let (_dir, dir) = work_dir();
    // 主 agent 自己的模型也要落在这张登记表里（两个端点各一个模型）
    let id = hub
        .create_session(wem_agent::agent::config::AgentRecord {
            settings: wem_agent::agent::config::SessionAgentSettings {
                model: "mock-main".to_string(),
                ..Default::default()
            },
            birth: wem_agent::agent::config::BirthRecord {
                working_dir: dir.clone(),
                ..Default::default()
            },
        })
        .expect("create session");
    let mut events = session_events(&hub, &id);
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件很久的活",
            None,
            Some("worker".into()),
            preset("slow-worker"),
        )
        .await
        .expect("spawn sub agent");

    // 等它真的跑起来：spawn 之后、run 起步之前也是 Running 的过渡态
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let state = session
            .agent_snapshot(&sub_id, None, 1)
            .await
            .expect("子 agent 应在成员表")
            .run_state;
        if sub_provider.call_count() >= 1 && matches!(state, Some(AgentRunState::Running)) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "子 agent 的 run 没跑起来（模型调用 {} 次，状态 {state:?}）",
            sub_provider.call_count()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    session
        .start_chat("把这个子 agent 停掉".into(), None, None, Vec::new())
        .await
        .expect("主 agent 起轮");

    // 两件事实都从主 agent 的事件流里看：工具执行成功 + 一条「已被打断」的通知
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let (mut stopped_tool_ok, mut stopped_notice) = (false, false);
    while !(stopped_tool_ok && stopped_notice) {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        let event = event.expect("event channel open");
        match event.update {
            wem_agent::agent::events::AgentUpdate::ToolCallEnd {
                id,
                summary,
                is_error,
                ..
            } if id == "call-1" && summary.contains("打断 agent worker") => {
                assert!(!is_error, "stop_sub_agent 应执行成功: {summary}");
                stopped_tool_ok = true;
            }
            wem_agent::agent::events::AgentUpdate::InputQueued { text, origin, .. }
                if origin.kind == "sub_agent" && text.contains("已被主 agent 打断") =>
            {
                stopped_notice = true;
            }
            _ => {}
        }
    }
    assert!(stopped_tool_ok, "主 agent 应能把在跑的子 agent 打断");
    assert!(stopped_notice, "打断后主 agent 要收到状态通知");

    // 打断 ≠ 释放：成员还在、状态落回空闲（30 秒那一轮是被取消掉的）
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let state = session
            .agent_snapshot(&sub_id, None, 1)
            .await
            .expect("打断不是释放：成员应还在")
            .run_state;
        if matches!(state, Some(AgentRunState::Idle)) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "打断后子 agent 应落回空闲（实际 {state:?}）"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 上下文保留：打断后照样能给它派活，它照常回报
    session
        .send_to_sub_agent(&sub_id, "接着说")
        .await
        .expect("打断后仍能给它派活");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut second_report = false;
    while !second_report {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        let event = event.expect("event channel open");
        if let wem_agent::agent::events::AgentUpdate::InputQueued { text, origin, .. } =
            event.update
            && origin.kind == "sub_agent"
            && text.contains("第二轮干完了")
        {
            second_report = true;
        }
    }
    assert!(second_report, "打断后的子 agent 应还能继续干活并回报");
}

/// 没在跑的子 agent 上调用 `stop_sub_agent`：明确报「没在跑」，不是静默成功，
/// 也不等于 release（成员还在）
#[tokio::test(flavor = "multi_thread")]
async fn stopping_an_idle_sub_agent_reports_that_it_is_not_running() {
    use wem_agent::agent::runtime::AgentRunState;
    let provider = Arc::new(MockProtocol::new(vec![
        Step::ToolCall {
            name: "send_to_main".into(),
            args: serde_json::json!({ "message": "我先收工了" }),
        },
        Step::Text("收工".into()),
    ]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let (_dir, dir) = work_dir();
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent("跑一轮就收工", None, Some("worker".into()), None)
        .await
        .expect("spawn sub agent");

    // 等它跑完并落回空闲（先等两轮脚本都被取走，再看状态）
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let state = session
            .agent_snapshot(&sub_id, None, 1)
            .await
            .expect("子 agent 应在成员表")
            .run_state;
        if provider.call_count() >= 2 && matches!(state, Some(AgentRunState::Idle)) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "子 agent 的一轮没有收工（模型调用 {} 次，状态 {state:?}）",
            provider.call_count()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // 脚本的两步都被它取走（回报 + 收尾）；之后主 agent 被通知叫起来可能再调一次
    assert!(
        provider.call_count() >= 2,
        "子 agent 应跑完脚本里的两步（实际 {} 次）",
        provider.call_count()
    );

    let error = session
        .stop_sub_agent(&sub_id)
        .await
        .expect_err("没在跑就该报错，不能静默成功");
    assert!(error.contains("没在跑"), "错误要明说没在跑: {error}");
    assert!(
        session
            .roster()
            .await
            .sub_agents
            .iter()
            .any(|e| e.id == sub_id),
        "没在跑时调用不该删除成员（那是 release_agent 的事）"
    );
}

/// 主 agent 事件流上看到的子 agent 来源通知：失败讣告几条、有没有打断通知、有没有回待机
#[derive(Default)]
struct SubAgentNotices {
    failures: usize,
    interrupts: usize,
    standby: bool,
}

impl SubAgentNotices {
    fn note(&mut self, update: &wem_agent::agent::events::AgentUpdate) {
        if let wem_agent::agent::events::AgentUpdate::InputQueued { text, origin, .. } = update
            && origin.kind == "sub_agent"
        {
            if text.contains("这一轮失败") {
                self.failures += 1;
            }
            if text.contains("已被主 agent 打断") {
                self.interrupts += 1;
            }
            self.standby |= text.contains("已回待机");
        }
    }
}

/// 两个模型各一份脚本的装配：主 agent 走 mock-main、子 agent 走 harness「worker-harness」
/// 里的 mock-sub。两个 TempDir 绑在结构体上活到用例结尾：会话还在落盘时目录没了，
/// 写进去的东西就没人收。解构时把它们也绑出来（不能写 ..：被忽略的字段在
/// let 语句末尾就 drop，工作目录没了后台命令起不来）
struct TwoModelRig {
    hub: Arc<SessionRegistry>,
    id: String,
    events:
        tokio::sync::broadcast::Receiver<wem_agent::agent::events::event_stream::SequencedUpdate>,
    main_provider: Arc<MockProtocol>,
    sub_provider: Arc<MockProtocol>,
    _data_root: tempfile::TempDir,
    _work_dir: tempfile::TempDir,
}

async fn two_model_session(main_steps: Vec<Step>, sub_steps: Vec<Step>) -> TwoModelRig {
    two_model_session_with_db(main_steps, sub_steps).await.0
}

/// 同上，连内存库一起交回（见 build_hub_with_two_providers_and_db）
async fn two_model_session_with_db(
    main_steps: Vec<Step>,
    sub_steps: Vec<Step>,
) -> (TwoModelRig, wem_db::Db) {
    let data_root = data_root();
    let main_provider = Arc::new(MockProtocol::new(main_steps));
    let sub_provider = Arc::new(MockProtocol::new(sub_steps));
    let (hub, db) = build_hub_with_two_providers_and_db(
        main_provider.clone(),
        sub_provider.clone(),
        harness_table(
            "worker-harness",
            wem_agent::agent::sessions::harness::HarnessConfig {
                model: Some("mock-sub".to_string()),
                thinking: None,
                tools: None,
                prompt: None,
                budget_tokens: None,
            },
        ),
        data_root.path(),
    );
    let (_dir, dir) = work_dir();
    let id = hub
        .create_session(wem_agent::agent::config::AgentRecord {
            settings: wem_agent::agent::config::SessionAgentSettings {
                model: "mock-main".to_string(),
                ..Default::default()
            },
            birth: wem_agent::agent::config::BirthRecord {
                working_dir: dir.clone(),
                ..Default::default()
            },
        })
        .expect("create session");
    let events = session_events(&hub, &id);
    (
        TwoModelRig {
            hub,
            id,
            events,
            main_provider,
            sub_provider,
            _data_root: data_root,
            _work_dir: _dir,
        },
        db,
    )
}

/// 等成员在名册上落回待机；到期限还没到就带着当前状态返回，由调用方断言
async fn wait_for_standby(
    session: &Arc<wem_agent::agent::sessions::session::Session>,
    sub_id: &str,
) -> RosterStatus {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let status = session
            .roster()
            .await
            .sub_agents
            .iter()
            .find(|entry| entry.id == sub_id)
            .expect("子 agent 应留在成员表")
            .status;
        if status == RosterStatus::Idle || tokio::time::Instant::now() >= deadline {
            return status;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 等模型的调用次数到达 n。往一个正在跑的成员队列里塞输入要等第一次调用发出之后：
/// 在那之前入队的 NextStep 输入会在这一轮的 open_turn 被取走，留不到取消后的续跑
async fn wait_for_calls(provider: &MockProtocol, n: usize, what: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while provider.call_count() < n {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}（模型调用 {} 次）",
            provider.call_count()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 队列续跑的那一轮（一轮被取消、队列里还有输入时由内核接着起，业务手里没有它的句柄）
/// 结束后，成员照样回待机：运行时 Idle，主 agent 收到一条「已回待机」状态通知。
/// 之前这靠内核把回调传给续跑的那一轮，漏传一次成员就永远停在上一轮的终态上
#[tokio::test(flavor = "multi_thread")]
async fn a_run_continued_by_the_queue_still_settles_the_member_back_to_standby() {
    let TwoModelRig {
        hub,
        id,
        mut events,
        sub_provider,
        main_provider: _,
        _data_root,
        _work_dir,
    } = two_model_session(
        // 打断的通知把主 agent 叫起来；回待机的通知可能在它那一轮结束前就排进队列，再多一轮
        vec![
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
        ],
        vec![
            // 第一轮跑得久：留出往它队列里塞一条指令、再打断它的窗口
            Step::Sleep(Duration::from_secs(30), "不会用到的回复".into()),
            // 续跑那一轮带着排队的指令跑完
            Step::Text("续跑跑完".into()),
        ],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件很久的活",
            None,
            Some("worker".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");

    // 等第一轮的模型调用真的发出，再往它队列里塞一条：忙时入队；没等到 step 边界第一轮就被
    // 打断，这条输入留在队列里，内核接着起的第二轮把它消费掉
    wait_for_calls(&sub_provider, 1, "子 agent 的第一轮没跑起来").await;
    session
        .send_to_sub_agent(&sub_id, "打断后接着干")
        .await
        .expect("忙时入队");
    session
        .stop_sub_agent(&sub_id)
        .await
        .expect("第一轮在跑，应能打断");

    // 第二次模型调用是续跑那一轮的凭据；它跑完成员要回待机
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while sub_provider.call_count() < 2 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "续跑那一轮没起（模型调用 {} 次）",
            sub_provider.call_count()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let status = wait_for_standby(&session, &sub_id).await;
    assert_eq!(status, RosterStatus::Idle, "续跑那一轮结束后成员应回待机");

    let mut seen = SubAgentNotices::default();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !(seen.interrupts >= 1 && seen.standby) {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        seen.note(&event.expect("event channel open").update);
    }
    assert!(
        seen.standby,
        "续跑那一轮回待机：主 agent 应收到回待机状态通知"
    );
    assert_eq!(
        seen.interrupts, 1,
        "打断第一轮：主 agent 应收到一条「已被打断」"
    );
    assert_eq!(
        seen.failures, 0,
        "被取消的第一轮由打断方收尾，观察任务不发失败讣告"
    );
}

/// 回归：打断等的是当前这一轮，不是成员表里早跑完的旧句柄。第一轮被打断、队列里那条输入
/// 让内核接着起了第二轮时再打断，必须等第二轮真的取消退出才返回；之前等的是第一轮的旧句柄，
/// 立刻返回，第二轮还在跑就把状态写成 Idle。两轮都被取消：收尾全归打断方，观察任务不发讣告
#[tokio::test(flavor = "multi_thread")]
async fn interrupting_waits_for_the_continued_run_instead_of_a_stale_handle() {
    let TwoModelRig {
        hub,
        id,
        mut events,
        sub_provider,
        main_provider: _,
        _data_root,
        _work_dir,
    } = two_model_session(
        vec![
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
        ],
        vec![
            // 两轮都跑得久：留出「正在跑」的窗口（30 秒睡不完就只能是被打断）
            Step::Sleep(Duration::from_secs(30), "不会跑完的回复".into()),
            Step::Sleep(Duration::from_secs(30), "不会跑完的回复".into()),
        ],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "干一件很久的活",
            None,
            Some("worker".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");
    wait_for_calls(&sub_provider, 1, "子 agent 的第一轮没跑起来").await;
    session
        .send_to_sub_agent(&sub_id, "打断后接着干")
        .await
        .expect("忙时入队");
    session
        .stop_sub_agent(&sub_id)
        .await
        .expect("第一轮在跑，应能打断");

    // 等续跑那一轮真的跑起来：第二次模型调用是它的凭据，同时运行态要是 Running
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let state = session
            .agent_snapshot(&sub_id, None, 1)
            .await
            .expect("子 agent 应在成员表")
            .run_state;
        if sub_provider.call_count() >= 2
            && state == Some(wem_agent::agent::runtime::AgentRunState::Running)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "续跑那一轮没跑起来（模型调用 {} 次，状态 {state:?}）",
            sub_provider.call_count()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // 先订阅子 agent 自己的事件流：第二次打断是否真的取消了续跑那一轮，只能从它的
    // RunSettled(Cancelled) 看出来——状态被写成 Idle 并不能证明那一轮停了
    let mut sub_events = session
        .agent_stream(&sub_id)
        .await
        .expect("子 agent 的事件流")
        .subscribe();

    session
        .stop_sub_agent(&sub_id)
        .await
        .expect("续跑那一轮在跑，应能打断");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut saw_cancelled = false;
    while !saw_cancelled {
        let Ok(event) = tokio::time::timeout_at(deadline, sub_events.recv()).await else {
            break;
        };
        saw_cancelled = matches!(
            event.expect("子 agent 事件流开着").update,
            wem_agent::agent::events::AgentUpdate::RunSettled {
                outcome: wem_agent::agent::runtime::RunOutcome::Cancelled
            }
        );
    }
    assert!(
        saw_cancelled,
        "第二次打断必须真的取消续跑那一轮：它的事件流上要出现 RunSettled(Cancelled)，而不是只把状态写成 Idle"
    );

    let status = wait_for_standby(&session, &sub_id).await;
    assert_eq!(status, RosterStatus::Idle, "打断后成员应落回待机");
    assert_eq!(
        sub_provider.call_count(),
        2,
        "打断后不该再有新一轮：续跑那一轮已把排队的输入消费掉"
    );

    let mut seen = SubAgentNotices::default();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while seen.interrupts < 2 {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        seen.note(&event.expect("event channel open").update);
    }
    assert_eq!(seen.interrupts, 2, "两次打断各一条「已被打断」的通知");
    assert_eq!(
        seen.failures, 0,
        "被取消的两轮都由打断方收尾，观察任务不发失败讣告"
    );
}

/// 每个用例一份独占工作目录：不拼固定名字，跑完随 TempDir 删除。
/// 返回 (目录本体, 路径)：目录本体必须绑到变量上活到用例结尾
fn work_dir() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().expect("系统临时目录不可用");
    let path = dir.path().to_path_buf();
    (dir, path)
}

fn new_session(hub: &Arc<SessionRegistry>, dir: &std::path::Path) -> String {
    hub.create_session(wem_agent::agent::config::AgentRecord {
        settings: wem_agent::agent::config::SessionAgentSettings {
            model: "mock-1".to_string(),
            ..Default::default()
        },
        birth: wem_agent::agent::config::BirthRecord {
            working_dir: dir.to_path_buf(),
            ..Default::default()
        },
        ..Default::default()
    })
    .expect("create session")
}

/// 收事件直到收口信号 RunSettled（失败路径同样发它，Error 只带原因）；
/// 返回 (是否见工具完成, 全文, 是否见错误)
async fn drain_until_settled(
    events: &mut tokio::sync::broadcast::Receiver<
        wem_agent::agent::events::event_stream::SequencedUpdate,
    >,
    timeout_secs: u64,
) -> (bool, String, Option<String>) {
    let mut tool_done = false;
    let mut text = String::new();
    let mut error = None;
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(timeout_secs), events.recv())
            .await
            .expect("事件通道超时（应为 RunSettled 收口）")
            .expect("广播通道关闭");
        match ev.update {
            wem_agent::agent::events::AgentUpdate::ToolCallEnd { .. } => tool_done = true,
            wem_agent::agent::events::AgentUpdate::TextDelta { text: t } => text.push_str(&t),
            wem_agent::agent::events::AgentUpdate::RunSettled { .. } => break,
            wem_agent::agent::events::AgentUpdate::Error { message } => {
                // Error 只是原因：收口信号随后就到，继续读到 RunSettled
                error = Some(message);
            }
            _ => {}
        }
    }
    (tool_done, text, error)
}

/// 订阅一个会话主 agent 的实时事件，走对外的那条路：取事件流再订阅
fn session_events(
    hub: &SessionRegistry,
    id: &str,
) -> tokio::sync::broadcast::Receiver<wem_agent::agent::events::event_stream::SequencedUpdate> {
    hub.get_event_sender(id)
        .expect("session events")
        .subscribe()
}

/// 收一个成员事件流上直到 RunSettled 的更新，留下调用方要的那几样（其余丢弃）
async fn collect_until_settled<T>(
    events: &mut tokio::sync::broadcast::Receiver<
        wem_agent::agent::events::event_stream::SequencedUpdate,
    >,
    mut keep: impl FnMut(AgentUpdate) -> Option<T>,
) -> Vec<T> {
    let mut kept = Vec::new();
    loop {
        let event = tokio::time::timeout(Duration::from_secs(15), events.recv())
            .await
            .expect("事件通道超时（应为 RunSettled 收口）")
            .expect("广播通道关闭");
        match event.update {
            AgentUpdate::RunSettled { .. } => return kept,
            update => kept.extend(keep(update)),
        }
    }
}

/// 一个成员这一轮的工具调用结果，按先后：(是否出错, 结果正文)
async fn tool_results_until_settled(
    events: &mut tokio::sync::broadcast::Receiver<
        wem_agent::agent::events::event_stream::SequencedUpdate,
    >,
) -> Vec<(bool, String)> {
    collect_until_settled(events, |update| match update {
        AgentUpdate::ToolCallEnd {
            result_summary,
            is_error,
            ..
        } => Some((is_error, result_summary)),
        _ => None,
    })
    .await
}

/// 一个成员的消息记录里全部工具结果，按先后：(是否出错, 正文)。成员一出生就在跑，
/// 事后才订阅它的事件流会漏掉前几步——消息记录是确定的那一份
async fn recorded_tool_results(
    session: &wem_agent::agent::sessions::session::Session,
    agent_id: &str,
) -> Vec<(bool, String)> {
    use wem_agent::repo::session_repo::HistoryEntry;
    use wem_agent_core::model::vocabulary::ContentBlock;

    let text_of = |blocks: &[ContentBlock]| {
        blocks
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    session
        .agent_history(agent_id, None, 100)
        .await
        .expect("读成员的消息记录")
        .entries
        .into_iter()
        .filter_map(|entry| match entry {
            HistoryEntry::Message { message, .. } => Some(message),
            _ => None,
        })
        .flat_map(|message| message.content().to_vec())
        .filter_map(|block| match block {
            ContentBlock::ToolResult {
                content, is_error, ..
            } => Some((is_error, text_of(&content))),
            _ => None,
        })
        .collect()
}

/// 等名册上出现第一个子 agent，交回它的 id（主 agent 经工具派发的用例拿不到返回值）
async fn first_sub_agent_id(session: &wem_agent::agent::sessions::session::Session) -> String {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(row) = session.roster().await.sub_agents.into_iter().next() {
            return row.id;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "主 agent 没派出子 agent"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// 等手动压缩的结果事件：成功是 SystemNotice，失败是 Error（带原因）。
/// 接受的答复里没有结果，结果只在这条流上
async fn await_compaction_result(
    events: &mut tokio::sync::broadcast::Receiver<
        wem_agent::agent::events::event_stream::SequencedUpdate,
    >,
) -> Result<(), String> {
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(15), events.recv())
            .await
            .expect("压缩结果事件应在 15s 内到达")
            .expect("广播通道关闭");
        match ev.update {
            wem_agent::agent::events::AgentUpdate::SystemNotice { text }
                if text.starts_with("上下文已压缩") =>
            {
                return Ok(());
            }
            wem_agent::agent::events::AgentUpdate::Error { message } => return Err(message),
            _ => {}
        }
    }
}

// ─── 场景 ─────────────────────────────────────────────────────

/// 首次进入会话时，MessageView 必须已经使用模型声明的预算，而不是等到
/// 第一轮组装后才从 200k 默认值校正；恢复的消息也必须立即计入估算。
#[tokio::test]
async fn first_context_snapshot_uses_model_budget_and_restored_usage() {
    let (_dir, dir) = work_dir();
    let provider = Arc::new(MockProtocol::new(vec![Step::Text("答复".into())]));
    let data_root = data_root();
    let hub = build_hub_with_ctx(provider, Some(123_456), data_root.path());
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).unwrap();

    let initial = session.context_view("main").await.unwrap();
    assert_eq!(initial.report.budget_tokens, 123_456);
    assert!(initial.report.used.system > 0);
    assert!(initial.report.used.tools > 0);
    assert_eq!(initial.report.used.messages, 0);

    // 留下一轮真实的对话：一条用户消息、一条回复
    let mut events = session_events(&hub, &id);
    hub.start_chat_stream(
        &id,
        "恢复后应立即计入上下文用量".into(),
        None,
        None,
        Vec::new(),
    )
    .await
    .unwrap();
    let (_, _, error) = drain_until_settled(&mut events, 15).await;
    assert!(error.is_none(), "{error:?}");
    assert!(hub.unload_session(&id).await);
    assert!(hub.load_session(&id).await);

    let restored = hub
        .get_session(&id)
        .unwrap()
        .context_view("main")
        .await
        .unwrap();
    assert_eq!(restored.report.budget_tokens, 123_456);
    assert!(restored.report.used.messages > 0);
}

/// 闲置卸载之后接着聊：会话换出内存，下一条消息把它从库重建。订阅者不断、
/// 纪元不变，两轮的问答都还在历史里
#[tokio::test]
async fn an_idle_unloaded_session_reloads_and_continues_the_conversation() {
    use std::time::Duration;
    use wem_agent::repo::session_repo::HistoryEntry;

    let (_dir, dir) = work_dir();
    let provider = Arc::new(MockProtocol::new(vec![
        Step::Text("第一轮答复".into()),
        Step::Text("第二轮答复".into()),
    ]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    let epoch = hub.get_event_sender(&id).unwrap().epoch().to_string();

    hub.start_chat_stream(&id, "第一问".into(), None, None, Vec::new())
        .await
        .unwrap();
    let (_, text, error) = drain_until_settled(&mut events, 15).await;
    assert!(error.is_none(), "不应有错误: {error:?}");
    assert!(text.contains("第一轮答复"), "第一轮答复应到达: {text:?}");

    // 第一轮收尾之后会话没有活：闲置门放行，runtime 换出内存
    assert_eq!(hub.unload_idle_sessions(Duration::ZERO).await, 1);
    assert!(hub.get_session(&id).is_none(), "会话表不再持有它的 runtime");

    // 再来一句：按需从库重建。订阅者还是卸载前那一个，纪元不变
    hub.start_chat_stream(&id, "第二问".into(), None, None, Vec::new())
        .await
        .unwrap();
    assert_eq!(
        hub.get_event_sender(&id).unwrap().epoch(),
        epoch,
        "重建认领停泊的通道"
    );
    let (_, text, error) = drain_until_settled(&mut events, 15).await;
    assert!(error.is_none(), "不应有错误: {error:?}");
    assert!(
        text.contains("第二轮答复"),
        "重建之后应从卸载前的订阅继续收到答复: {text:?}"
    );
    assert_eq!(provider.call_count(), 2, "两轮各一次模型调用");

    // 历史还在：两问两答都能翻到
    let page = hub
        .agent_history(&id, "main", None, 100)
        .await
        .expect("历史分页");
    let texts: Vec<String> = page
        .entries
        .iter()
        .filter_map(|entry| match entry {
            HistoryEntry::Message { message, .. } => message.text_content().map(str::to_string),
            _ => None,
        })
        .collect();
    for expected in ["第一问", "第一轮答复", "第二问", "第二轮答复"] {
        assert!(
            texts.iter().any(|text| text == expected),
            "历史里应有 {expected}: {texts:?}"
        );
    }
}

/// 压缩过的会话闲置卸载再重建：模型视图从折叠下界装载，与卸载前内存里的那份
/// 逐条相同——重建不再读已被压缩掉的原始历史，视图却一字不差；界面历史照旧
/// 从全量读，被压缩掉的原文仍翻得到
#[tokio::test]
async fn a_compacted_session_rebuilds_the_same_context_from_the_fold_start() {
    use std::time::Duration;
    use wem_agent::agent::context::ContextView;
    use wem_agent_core::agent::runtime::ContextEntry;

    let (_dir, dir) = work_dir();
    let provider = Arc::new(MockProtocol::new(vec![
        Step::Text("第一轮答复".into()),
        Step::Text("第二轮答复".into()),
        Step::Text("第三轮答复".into()),
    ]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    for i in 0..3 {
        hub.start_chat_stream(&id, format!("问题{i}"), None, None, Vec::new())
            .await
            .unwrap();
        let (_, _, error) = drain_until_settled(&mut events, 15).await;
        assert!(error.is_none(), "不应有错误: {error:?}");
    }
    let session = hub.get_session(&id).unwrap();
    session.force_compact().await.unwrap();
    // 答复只是接受：压缩结果在事件流上等到之后，视图才是压缩后的
    await_compaction_result(&mut events)
        .await
        .expect("压缩成功");

    // 模型视角的对话条目。环境基线是 Runtime 条目（不是消息），不参与比较
    let conversation = |view: &ContextView| -> Vec<String> {
        view.context
            .entries
            .iter()
            .filter_map(|entry| match entry {
                ContextEntry::Message(message) => Some(format!("{message:?}")),
                _ => None,
            })
            .collect()
    };
    let before = conversation(&session.context_view("main").await.unwrap());
    assert!(
        before
            .iter()
            .any(|message| message.contains("mock compact summary")),
        "前提：历史已压缩"
    );
    assert_eq!(before.len(), 5, "前提：压缩后视图 = 摘要 + 保留的 4 条尾部");

    assert_eq!(hub.unload_idle_sessions(Duration::ZERO).await, 1);
    assert!(hub.load_session(&id).await);
    let after = conversation(
        &hub.get_session(&id)
            .unwrap()
            .context_view("main")
            .await
            .unwrap(),
    );
    assert_eq!(after, before, "重建后的模型视图与卸载前逐条相同");

    // 界面历史照旧从全量读：被压缩掉的原文仍翻得到
    let page = hub
        .agent_history(&id, "main", None, 100)
        .await
        .expect("历史分页");
    let texts: Vec<String> = page
        .entries
        .iter()
        .filter_map(|entry| match entry {
            wem_agent::repo::session_repo::HistoryEntry::Message { message, .. } => {
                message.text_content().map(str::to_string)
            }
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|text| text == "问题0"),
        "压缩只影响模型视图，不影响界面历史: {texts:?}"
    );
}

/// 手动压缩的答复只表示接受：摘要还卡在模型那边时 force_compact 已经返回，
/// 压缩期间再来一次被拒绝；放行之后成功通知才经事件流到达，运行位随之复位
#[tokio::test]
async fn force_compact_returns_before_the_summary_completes() {
    use wem_agent::agent::context::ContextView;
    use wem_agent::agent::message::MessageKind;
    use wem_agent_core::agent::runtime::ContextEntry;

    let (_dir, dir) = work_dir();
    let provider = Arc::new(
        MockProtocol::new(vec![
            Step::Text("第一轮答复".into()),
            Step::Text("第二轮答复".into()),
            Step::Text("第三轮答复".into()),
        ])
        .holding_compact(),
    );
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    for i in 0..3 {
        hub.start_chat_stream(&id, format!("问题{i}"), None, None, Vec::new())
            .await
            .unwrap();
        let (_, _, error) = drain_until_settled(&mut events, 15).await;
        assert!(error.is_none(), "不应有错误: {error:?}");
    }
    let session = hub.get_session(&id).unwrap();

    tokio::time::timeout(Duration::from_secs(5), session.force_compact())
        .await
        .expect("摘要卡着不放行，force_compact 也必须立刻返回")
        .expect("空闲会话的压缩请求应被接受");
    let refused = session
        .force_compact()
        .await
        .expect_err("压缩进行中再次请求应被拒绝");
    assert!(
        refused.contains("正在运行或压缩中"),
        "拒绝原因要说清是忙: {refused}"
    );

    provider.release_compact();
    await_compaction_result(&mut events)
        .await
        .expect("压缩成功通知");
    assert!(
        !session.runtime().lock().await.is_busy(),
        "压缩结束后运行位要复位"
    );
    let view: ContextView = session.context_view("main").await.unwrap();
    assert!(
        view.context.entries.iter().any(|entry| match entry {
            ContextEntry::Message(message) if message.kind() == &MessageKind::Compact => true,
            _ => false,
        }),
        "视图里应有压缩摘要"
    );
}

/// 摘要失败：Error 事件带原因到达，运行位已复位、上下文原样，之后照常起新一轮
#[tokio::test]
async fn a_failed_summary_reports_an_error_and_releases_the_run_slot() {
    let (_dir, dir) = work_dir();
    let provider = Arc::new(
        MockProtocol::new(vec![
            Step::Text("第一轮答复".into()),
            Step::Text("第二轮答复".into()),
            Step::Text("第三轮答复".into()),
            Step::Text("第四轮答复".into()),
        ])
        .failing_compact("连接被重置"),
    );
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    for i in 0..3 {
        hub.start_chat_stream(&id, format!("问题{i}"), None, None, Vec::new())
            .await
            .unwrap();
        let (_, _, error) = drain_until_settled(&mut events, 15).await;
        assert!(error.is_none(), "不应有错误: {error:?}");
    }
    let session = hub.get_session(&id).unwrap();
    let before = session
        .context_view("main")
        .await
        .unwrap()
        .context
        .entries
        .len();

    session.force_compact().await.expect("接受压缩");
    let message = await_compaction_result(&mut events)
        .await
        .expect_err("摘要失败应报 Error");
    assert!(
        message.starts_with("压缩未完成：")
            && message.contains("连接被重置")
            && message.contains("未改动"),
        "错误要说清原因与状态: {message}"
    );
    assert!(
        !session.runtime().lock().await.is_busy(),
        "失败也要复位运行位"
    );
    assert_eq!(
        session
            .context_view("main")
            .await
            .unwrap()
            .context
            .entries
            .len(),
        before,
        "失败不改上下文"
    );

    hub.start_chat_stream(&id, "第四问".to_string(), None, None, Vec::new())
        .await
        .expect("运行位已复位，新一轮能起跑");
    let (_, text, error) = drain_until_settled(&mut events, 15).await;
    assert!(error.is_none(), "不应有错误: {error:?}");
    assert!(text.contains("第四轮答复"), "新一轮照常答复: {text:?}");
}

/// 工具调用全链路：模型吐 read_file 调用 → 真实执行 → 结果回灌 → 模型收尾
#[tokio::test(flavor = "multi_thread")]
async fn tool_call_roundtrip_end_to_end() {
    let (_dir, dir) = work_dir();
    std::fs::write(dir.join("a.txt"), "hello-e2e").unwrap();

    let provider = Arc::new(MockProtocol::new(vec![
        Step::ToolCall {
            name: "read_file".into(),
            args: serde_json::json!({"files": [{"path": "a.txt"}]}),
        },
        Step::Text("我已经读完了".into()),
    ]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    hub.start_chat_stream(&id, "读文件".into(), None, None, Vec::new())
        .await
        .unwrap();

    let (tool_done, text, error) = drain_until_settled(&mut events, 15).await;
    assert!(error.is_none(), "不应有错误: {error:?}");
    assert!(tool_done, "应看到工具完成事件");
    assert!(text.contains("我已经读完了"), "模型续答应到达: {text:?}");
    // provider 被调用 2 次（工具步 + 收尾步）
    assert_eq!(provider.call_count(), 2, "工具调用后应续跑一步");
}

/// 参数鲁棒修复：模型给的参数串带多余尾巴（JSON 后跟说明文字）→ 取有效
/// 前缀照常执行，结果尾部附正确用法提示——一次本可执行的调用不判死
#[tokio::test(flavor = "multi_thread")]
async fn repaired_tool_args_execute_and_carry_usage_hint() {
    let (_dir, dir) = work_dir();
    std::fs::write(dir.join("a.txt"), "hello-repair").unwrap();

    let provider = Arc::new(MockProtocol::new(vec![
        Step::ToolCallRaw {
            name: "read_file".into(),
            args_json: r#"{"files":[{"path":"a.txt"}]} 注意这是相对工作目录的路径"#.into(),
        },
        Step::Text("读完了".into()),
    ]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    hub.start_chat_stream(&id, "读文件".into(), None, None, Vec::new())
        .await
        .unwrap();

    let mut result = String::new();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(15), events.recv())
            .await
            .expect("事件通道超时")
            .expect("广播通道关闭");
        match ev.update {
            wem_agent::agent::events::AgentUpdate::ToolCallEnd { result_summary, .. } => {
                result.push_str(&result_summary)
            }
            wem_agent::agent::events::AgentUpdate::RunSettled { .. } => break,
            wem_agent::agent::events::AgentUpdate::Error { message } => {
                panic!("不应有错误: {message}")
            }
            _ => {}
        }
    }
    assert!(
        result.contains("hello-repair"),
        "修复后的参数应真正执行: {result}"
    );
    assert!(
        result.contains("[hint]") && result.contains("正确用法"),
        "执行后应附正确用法提示: {result}"
    );
}

/// 名字兼容层：模型调 read（别名）给单数 path → 入口映射成 read_file、
/// 参数归一成 files[0]，照常执行；结果尾部回灌说明与正确用法。
/// 回归实拍：read 不在当前 agent 可用集合时只有最近邻建议、不执行
#[tokio::test(flavor = "multi_thread")]
async fn aliased_tool_name_and_args_execute_with_hint() {
    let (_dir, dir) = work_dir();
    std::fs::write(dir.join("a.txt"), "hello-alias").unwrap();

    let provider = Arc::new(MockProtocol::new(vec![
        Step::ToolCall {
            name: "read".into(),
            args: serde_json::json!({"path": "a.txt"}),
        },
        Step::Text("读完了".into()),
    ]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    hub.start_chat_stream(&id, "读文件".into(), None, None, Vec::new())
        .await
        .unwrap();

    let mut result = String::new();
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(15), events.recv())
            .await
            .expect("事件通道超时")
            .expect("广播通道关闭");
        match ev.update {
            wem_agent::agent::events::AgentUpdate::ToolCallEnd { result_summary, .. } => {
                result.push_str(&result_summary)
            }
            wem_agent::agent::events::AgentUpdate::RunSettled { .. } => break,
            wem_agent::agent::events::AgentUpdate::Error { message } => {
                panic!("别名调用不应失败: {message}")
            }
            _ => {}
        }
    }
    assert!(
        result.contains("hello-alias"),
        "别名 read 应映射到 read_file 并真正执行: {result}"
    );
    assert!(
        result.contains("[hint]") && result.contains("read_file"),
        "执行后应回灌规范名说明: {result}"
    );
}

/// 中断后的队列契约：「等本轮结束」的消息由新一轮接力投递。
/// 回归实拍 bug——中断时这类条目既不投递也不作废，永远躺在队列里
///（「消息队列里老是一条消息不发出去」）：循环内的排干点只覆盖正常收尾，
/// 中断在到达它之前就退出了
#[tokio::test(flavor = "multi_thread")]
async fn queued_next_turn_input_is_delivered_after_abort() {
    let (_dir, dir) = work_dir();
    let provider = Arc::new(MockProtocol::new(vec![
        // 第一轮跑得久一点，留出「运行中排队 + 中断」的窗口
        Step::Sleep(Duration::from_millis(400), "第一轮".into()),
        Step::Text("第二轮".into()),
    ]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let session = hub.get_session(&id).expect("session");

    session
        .start_chat("第一条".into(), None, None, Vec::new())
        .await
        .expect("起第一轮");
    // 等第一轮真的进到模型调用再排队：靠 sleep 排顺序在满负载下不可靠——第一轮
    // 还没发出去就被中断的话，之后接力那一轮就是唯一一次调用，次数断言会误报
    for _ in 0..200 {
        if provider.call_count() >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(provider.call_count(), 1, "前提：第一轮已进入模型调用");
    session
        .start_chat("排队消息".into(), None, None, Vec::new())
        .await
        .expect("忙碌时入队");
    assert_eq!(
        session.queued_inputs().await.len(),
        1,
        "忙碌时第二条应入队（等本轮结束）"
    );

    session.abort().await;

    // 中断后：异常出口把排队消息交给新一轮投递 → 第二次模型调用
    for _ in 0..200 {
        if provider.call_count() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        provider.call_count() >= 2,
        "中断后排队消息应由新一轮投递（实际模型调用 {} 次）",
        provider.call_count()
    );
    assert!(
        session.queued_inputs().await.is_empty(),
        "排队消息已投递，队列应清空"
    );
}

/// 超窗兜底：建立即报超长 → 填账 + 压缩 → 重发一次成功。
/// 先预热三轮把上下文撑过 compact 的最小消息数（keep_tail=4）
#[tokio::test(flavor = "multi_thread")]
async fn context_overflow_recovers_via_compaction() {
    let (_dir, dir) = work_dir();
    let provider = Arc::new(MockProtocol::new(vec![
        Step::Text("第一轮".into()),
        Step::Text("第二轮".into()),
        Step::Text("第三轮".into()),
        Step::Fail(ModelApiError::ContextTooLong {
            message: "prompt is too long: 210000 tokens".into(),
        }),
        Step::Text("恢复后的答复".into()),
    ]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    for i in 0..3 {
        let prompt = format!("问题{i} {}", "x".repeat(60_000));
        hub.start_chat_stream(&id, prompt, None, None, Vec::new())
            .await
            .unwrap();
        let (_, _, err) = drain_until_settled(&mut events, 15).await;
        assert!(err.is_none(), "预热轮不应失败: {err:?}");
    }

    // 第四轮触发超长 → 恢复 → 重发
    hub.start_chat_stream(&id, "触发超窗".into(), None, None, Vec::new())
        .await
        .unwrap();
    let (_, text, error) = drain_until_settled(&mut events, 15).await;
    assert!(error.is_none(), "超窗应被兜底而非失败: {error:?}");
    assert!(
        text.contains("恢复后的答复"),
        "重发后的答复应到达: {text:?}"
    );
    // 3 轮预热 + 首败 + 压缩重发
    assert_eq!(provider.call_count(), 5, "应压缩后重发一次");
}

/// 断流保全：吐出部分文本后流断 → 部分内容落盘为 assistant 消息，
/// 轮次以可恢复错误收尾（不自动重放）
#[tokio::test(flavor = "multi_thread")]
async fn broken_stream_preserves_partial_output() {
    let (_dir, dir) = work_dir();
    let provider = Arc::new(MockProtocol::new(vec![Step::BrokenStream(
        "部分内容".into(),
    )]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    hub.start_chat_stream(&id, "hi".into(), None, None, Vec::new())
        .await
        .unwrap();

    let (_, _, error) = drain_until_settled(&mut events, 15).await;
    let err = error.expect("断流应以错误收尾");
    assert!(err.contains("已保留"), "错误文案应说明内容已保留: {err:?}");
    assert_eq!(provider.call_count(), 1, "有产出不重放");

    // 部分内容落盘：从会话历史里读回
    let messages = hub
        .get_session(&id)
        .expect("会话对象")
        .search_history("部分内容", 5);
    assert!(
        !messages.is_empty(),
        "已产出的部分文本应落盘（search 查得到）"
    );
}

/// 到预算不再直接杀 run：先注入一条收尾提醒，模型照常结束这一轮；只有它
/// 不理提醒、用量涨到上限的 1.5 倍才硬停
#[tokio::test(flavor = "multi_thread")]
async fn budget_nudges_the_model_to_wrap_up_instead_of_killing_the_run() {
    let (_dir, dir) = work_dir();
    let provider = Arc::new(MockProtocol::new(vec![
        Step::Text("第一段".into()),
        Step::Text("第二段".into()),
    ]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = hub
        .create_session(wem_agent::agent::config::AgentRecord {
            settings: wem_agent::agent::config::SessionAgentSettings {
                model: "mock-1".to_string(),
                ..Default::default()
            },
            birth: wem_agent::agent::config::BirthRecord {
                working_dir: dir.clone(),
                // 每次调用 usage 10+5=15 > 5：第一步即到线
                budget_tokens: Some(5),
                ..Default::default()
            },
        })
        .expect("create session");
    let mut events = session_events(&hub, &id);
    hub.start_chat_stream(&id, "hi".into(), None, None, Vec::new())
        .await
        .unwrap();

    let mut nudge = None;
    let mut error = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        let event = event.expect("event channel open");
        match event.update {
            wem_agent::agent::events::AgentUpdate::SystemNotice { text } => nudge = Some(text),
            wem_agent::agent::events::AgentUpdate::Error { message } => error = Some(message),
            wem_agent::agent::events::AgentUpdate::RunSettled { .. } => break,
            _ => {}
        }
    }
    assert!(
        error.is_none(),
        "到预算应请模型收尾，不该直接报错: {error:?}"
    );
    let nudge = nudge.expect("到预算应有一条收尾提醒");
    assert!(nudge.contains("预算"), "提醒要说明是预算到顶: {nudge:?}");
}

/// 会话快照必须携带上下文占用：TUI 的 ctx% 在重订阅（断线恢复 / 事件滞后
/// 触发的快照重取）时靠它回填——快照里 usage 为 0 会让状态栏显示 ctx 0%
/// （中断一轮后紧跟一次重订阅即会现形）
#[tokio::test(flavor = "multi_thread")]
async fn snapshot_carries_context_usage() {
    let (_dir, dir) = work_dir();
    let provider = Arc::new(MockProtocol::new(vec![Step::Text("答复".into())]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);
    hub.start_chat_stream(&id, "hi".into(), None, None, Vec::new())
        .await
        .unwrap();
    let (_, _, error) = drain_until_settled(&mut events, 15).await;
    assert!(error.is_none(), "不应有错误: {error:?}");

    let snap = hub
        .agent_snapshot(&id, "main", None, 10)
        .await
        .expect("会话快照应可读取");
    assert!(
        snap.context_report.used.total > 0,
        "会话快照应携带上下文占用（0 会让重订阅把 ctx% 冲成 0）: {:?}",
        snap.context_report.used
    );
    assert!(
        snap.context_report.budget_tokens > 0,
        "快照应携带上下文预算"
    );
}

/// 同一 request_id 投递两次只处理一次：只起一轮、上下文里只有一份。
///
/// 回归：幂等判定曾在 session 侧、入队却在 deliver 的锁里，两次检查不在同一个
/// 临界区——并发重试两边都能通过预检查，同一条用户消息入队两遍（上下文两份，
/// 收尾后还能再起一轮）。
#[tokio::test(flavor = "multi_thread")]
async fn duplicate_request_id_is_delivered_once() {
    let (_dir, dir) = work_dir();
    let provider = Arc::new(MockProtocol::new(vec![Step::Text("答复".into())]));
    let data_root = data_root();
    let hub = build_hub(provider.clone(), data_root.path());
    let id = new_session(&hub, &dir);
    let mut events = session_events(&hub, &id);

    // 并发重试：两条同 request_id 的投递同时进来
    let (first, second) = tokio::join!(
        hub.start_chat_stream(
            &id,
            "只处理一次".into(),
            Some("req-1".into()),
            None,
            Vec::new()
        ),
        hub.start_chat_stream(
            &id,
            "只处理一次".into(),
            Some("req-1".into()),
            None,
            Vec::new()
        ),
    );
    // 两条都可能拿到「已在处理」的幂等回执；也可能其中一条落在那一轮跑完之后
    //（报重复）。两者都不许是别的错误，更不许都去起轮
    for result in [&first, &second] {
        match result {
            Ok(()) => {}
            Err(wem_agent::agent::sessions::StartChatError::DuplicateRequestId) => {}
            Err(other) => panic!("同一 request_id 的投递只应幂等放行或报重复: {other:?}"),
        }
    }

    let (_, _, error) = drain_until_settled(&mut events, 15).await;
    assert!(error.is_none(), "不应有错误: {error:?}");
    assert_eq!(provider.call_count(), 1, "同一 request_id 只起一轮");

    let page = hub
        .agent_history(&id, "main", None, 100)
        .await
        .expect("历史分页");
    let delivered = page
        .entries
        .iter()
        .filter(|entry| match entry {
            wem_agent::repo::session_repo::HistoryEntry::Message { message, .. } => {
                message.role() == wem_agent_core::model::vocabulary::Role::User
                    && message.text_content() == Some("只处理一次")
            }
            _ => false,
        })
        .count();
    assert_eq!(delivered, 1, "同一 request_id 只落盘一次");

    // 一轮跑完之后再重试：已处理完 → 拒绝重复
    let retry = hub
        .start_chat_stream(
            &id,
            "只处理一次".into(),
            Some("req-1".into()),
            None,
            Vec::new(),
        )
        .await;
    assert!(
        matches!(
            retry,
            Err(wem_agent::agent::sessions::StartChatError::DuplicateRequestId)
        ),
        "已处理完的 request_id 重试应报重复: {retry:?}"
    );
}

/// 子 agent 在等后台任务时可以结束本轮并回 Idle：完成通知随后会把它唤醒继续，
/// 不用轮询 task_output 或反复设 timer。
/// 等任务的待机不是结束：这一轮收尾不报「已回待机」（报了的话，之后每次任务
/// 唤醒 → 收尾都再报一条）；任务完成叫醒它的那一轮收尾时任务已清空，才报那一条
#[tokio::test(flavor = "multi_thread")]
async fn sub_agent_may_end_run_while_waiting_on_background_task() {
    let TwoModelRig {
        hub,
        id,
        mut events,
        sub_provider,
        main_provider,
        _data_root,
        _work_dir,
    } = two_model_session(
        vec![
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
        ],
        vec![
            Step::ToolCall {
                name: "shell_exec".into(),
                args: serde_json::json!({
                    "command": if cfg!(windows) {
                        // 纯 Start-Sleep 会被工具层的「纯等待检查」拒掉（那是反面用法），
                        // 用循环表达「真在跑的长任务」。跑得够久，让第一轮收尾与下面的
                        // 标记栏杆先落地，任务完成不会撞进负断言
                        "1..6 | ForEach-Object { Start-Sleep -Seconds 1 }"
                    } else {
                        "for i in $(seq 1 6); do sleep 1; done"
                    },
                    "description": "长时间构建",
                    "run_in_background": true
                }),
            },
            Step::Text("后台任务已启动，等它跑完".into()),
            // 续跑那一轮先睡再回：它的收尾被挡在下面的负断言之后，不与第一轮的通知混淆
            Step::Sleep(Duration::from_secs(2), "后台任务跑完了".into()),
        ],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "跑一次构建并汇报",
            None,
            Some("builder".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");

    // 先等它真正跑完脚本里的两步：spawn 之后、run 起步之前也是 idle，
    // 只看 idle 会立刻成立（第一版就是这么假绿的）
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let (status, ran) = loop {
        let roster = session.roster().await;
        let entry = roster
            .sub_agents
            .iter()
            .find(|e| e.id == sub_id)
            .expect("子 agent 应留在成员表");
        let ran = sub_provider.call_count() >= 2;
        if (ran && entry.status == RosterStatus::Idle) || tokio::time::Instant::now() >= deadline {
            break (entry.status, ran);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(
        ran,
        "子 agent 应跑完脚本里的两步（实际 provider 调用 {} 次，状态 {status:?}）",
        sub_provider.call_count()
    );
    assert_eq!(
        status,
        RosterStatus::Idle,
        "在等后台任务时应允许结束本轮回 Idle（实际 {status:?}）"
    );
    assert_eq!(
        sub_provider.call_count(),
        2,
        "脚本两步跑完就收尾，不多起一轮"
    );

    // 名册照旧：idle，但名下还有 1 个任务在跑
    let row = session
        .roster()
        .await
        .sub_agents
        .into_iter()
        .find(|e| e.id == sub_id)
        .expect("子 agent 应留在成员表");
    assert_eq!(row.running_tasks, 1, "等任务的 idle 在名册上带任务数");

    // 明确栏杆：让子 agent 给主 agent 发一条走同一通知泵的标记，等它到主 agent 事件流上。
    // 通知泵先到先出：第一轮收尾若误发了「已回待机」，它必排在标记之前
    let premature = standby_before_marker(&session, &sub_id, &mut events, "第一轮收尾的标记").await;
    assert!(
        premature.is_empty(),
        "等后台任务的待机不是结束，主 agent 不该收到「已回待机」：{premature:?}"
    );
    wait_for_calls(&main_provider, 1, "标记通知应叫醒主 agent").await;

    // 任务完成叫醒它续跑（第三次模型调用是凭据）。续跑那一轮的模型还在睡，它自己的
    // 收尾没有发生：此刻主 agent 流上若有第二条「已回待机」，只能是第一轮收尾发的
    wait_for_calls(&sub_provider, 3, "任务完成应叫醒子 agent 续跑").await;
    assert_eq!(
        main_provider.call_count(),
        1,
        "到这里只有标记叫醒过主 agent，续跑还没收尾，不该有第二条待机通知"
    );

    // 续跑那一轮结束：任务已清空，这一回才报待机
    let mut standby_text = None;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline && standby_text.is_none() {
        let Ok(event) = tokio::time::timeout_at(deadline, events.recv()).await else {
            break;
        };
        if let wem_agent::agent::events::AgentUpdate::InputQueued { text, origin, .. } =
            event.expect("event channel open").update
            && origin.kind == "sub_agent"
            && text.contains("已回待机")
        {
            standby_text = Some(text);
        }
    }
    assert!(
        standby_text.is_some(),
        "续跑那一轮结束、任务已清空：主 agent 应收到「已回待机」"
    );
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle,
        "续跑那一轮结束后成员应回待机"
    );
    assert_eq!(sub_provider.call_count(), 3, "续跑一轮跑完就收尾，不再起轮");
    let row = session
        .roster()
        .await
        .sub_agents
        .into_iter()
        .find(|e| e.id == sub_id)
        .expect("子 agent 应留在成员表");
    assert_eq!(row.running_tasks, 0, "任务清空后的 idle 才是真空闲");
    wait_for_calls(&main_provider, 2, "真正的回待机通知应叫醒主 agent").await;

    // 收尾：销毁会话才能真正取消子 agent 的后台命令（abort 只取消主 agent 当前轮，碰不到它）
    assert!(hub.destroy_session(&id).await, "会话应可销毁");
}

/// 等任务的待机押在「任务完成会叫醒它」上；用户在面板上终止那个任务时这条假设不成立：
/// 取消不产生完成通知（executor 与 pty 的取消分支都只落 Cancelled），没人叫醒成员，
/// 它上一轮收尾时压下的那条「已回待机」就永远不发。终止的一方是唯一知道「这个任务
/// 正在被拿走」的地方：成员已回待机、名下没有别的任务时，由它补发
#[tokio::test(flavor = "multi_thread")]
async fn a_member_whose_last_task_was_terminated_still_reports_standby() {
    let TwoModelRig {
        hub,
        id,
        mut events,
        sub_provider,
        main_provider,
        _data_root,
        _work_dir,
    } = two_model_session(
        vec![
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
            Step::Text("知道了".into()),
        ],
        vec![
            Step::ToolCall {
                name: "shell_exec".into(),
                args: serde_json::json!({
                    "command": if cfg!(windows) {
                        "1..60 | ForEach-Object { Start-Sleep -Seconds 1 }"
                    } else {
                        "for i in $(seq 1 60); do sleep 1; done"
                    },
                    "description": "长时间构建",
                    "run_in_background": true
                }),
            },
            Step::Text("后台任务已启动，等它跑完".into()),
        ],
    )
    .await;
    let session = hub.get_session(&id).expect("session");
    let sub_id = session
        .spawn_sub_agent(
            "跑一次构建并汇报",
            None,
            Some("builder".into()),
            preset("worker-harness"),
        )
        .await
        .expect("spawn sub agent");

    // 起点同上一条用例：脚本两步跑完、成员 idle、名下一个任务在跑、没有待机通知
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let (status, running) = loop {
        let roster = session.roster().await;
        let entry = roster
            .sub_agents
            .iter()
            .find(|e| e.id == sub_id)
            .expect("子 agent 应留在成员表");
        let ran = sub_provider.call_count() >= 2;
        if (ran && entry.status == RosterStatus::Idle) || tokio::time::Instant::now() >= deadline {
            break (entry.status, (ran, entry.running_tasks));
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(
        (status, running),
        (RosterStatus::Idle, (true, 1)),
        "脚本两步跑完、成员 idle、名下一个任务在跑"
    );
    // 明确栏杆：标记通知走同一条通知泵，等它到主 agent 事件流上；第一轮收尾若误发了
    // 「已回待机」，必已排在标记之前送到
    let premature = standby_before_marker(&session, &sub_id, &mut events, "终止前的标记").await;
    assert!(
        premature.is_empty(),
        "任务还在跑：这一轮收尾不报待机：{premature:?}"
    );
    wait_for_calls(&main_provider, 1, "标记通知应叫醒主 agent").await;
    assert_eq!(
        main_provider.call_count(),
        1,
        "终止前只有标记叫醒过主 agent"
    );

    // 用户在面板上终止成员的那个任务：停止入口生效，任务落 Cancelled、名下清空
    let task_id = session
        .roster()
        .await
        .tasks
        .into_iter()
        .find(|task| task.agent_id.as_deref() == Some(sub_id.as_str()))
        .expect("成员的任务行")
        .id;
    assert!(
        session
            .terminate_task(&task_id)
            .await
            .expect("终止成员的任务"),
        "任务还在跑，停止入口应生效"
    );
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let running = session
            .roster()
            .await
            .sub_agents
            .iter()
            .find(|e| e.id == sub_id)
            .expect("子 agent 应留在成员表")
            .running_tasks;
        if running == 0 || tokio::time::Instant::now() >= deadline {
            assert_eq!(running, 0, "终止后成员名下应清空");
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    assert!(
        standby_notice_within(&mut events, Duration::from_secs(10))
            .await
            .is_some(),
        "任务被终止、没有完成通知叫醒它：待机通知要补上，否则主 agent 永远等不到"
    );
    assert_eq!(
        wait_for_standby(&session, &sub_id).await,
        RosterStatus::Idle,
        "成员仍在待机"
    );
    assert_eq!(
        sub_provider.call_count(),
        2,
        "补的是通知，不叫醒成员再跑一轮"
    );
    wait_for_calls(&main_provider, 2, "补发的待机通知应叫醒主 agent").await;

    assert!(hub.destroy_session(&id).await, "会话应可销毁");
}

/// 主 agent 事件流上等到下一条「已回待机」（其余更新丢弃）；上限内没等到交回 None
async fn standby_notice_within(
    events: &mut tokio::sync::broadcast::Receiver<
        wem_agent::agent::events::event_stream::SequencedUpdate,
    >,
    limit: Duration,
) -> Option<String> {
    let deadline = tokio::time::Instant::now() + limit;
    while let Ok(Ok(event)) = tokio::time::timeout_at(deadline, events.recv()).await {
        if let AgentUpdate::InputQueued { text, origin, .. } = event.update
            && origin.kind == "sub_agent"
            && text.contains("已回待机")
        {
            return Some(text);
        }
    }
    None
}

/// 让子 agent 给主 agent 发一条走同一通知泵的标记，等它出现在主 agent 事件流上。
/// 通知泵先到先出：交回标记之前收到的「已回待机」文本（空 = 标记之前没有误发）
async fn standby_before_marker(
    session: &std::sync::Arc<wem_agent::agent::sessions::session::Session>,
    sub_id: &str,
    events: &mut tokio::sync::broadcast::Receiver<
        wem_agent::agent::events::event_stream::SequencedUpdate,
    >,
    marker: &str,
) -> Vec<String> {
    session
        .sub_send_to_main(sub_id, marker)
        .await
        .expect("子 agent 应能给主 agent 发标记");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut standby = Vec::new();
    loop {
        let event = tokio::time::timeout_at(deadline, events.recv())
            .await
            .expect("标记通知应在时限内到达主 agent 事件流")
            .expect("事件通道开着");
        if let AgentUpdate::InputQueued { text, origin, .. } = event.update
            && origin.kind == "sub_agent"
        {
            if text.contains(marker) {
                return standby;
            }
            if text.contains("已回待机") {
                standby.push(text);
            }
        }
    }
}
