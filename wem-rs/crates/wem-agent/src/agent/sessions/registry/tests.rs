//! 会话注册表与生命周期的场景测试：装配、隔离、停泊、销毁、文件读取。

use super::*;

/// 建会话的 model 认清单里的选择串（<端点>/<模型>），落到配置里的是裸模型名
///（roster 与发给 API 的名字都读它）；裸名与空串原样不动
#[tokio::test]
async fn create_session_stores_the_bare_model_name_for_a_prefixed_selection() {
    use crate::agent::catalog::build_catalog;
    use crate::agent::catalog::declaration::{EndpointInfo, test_model};
    use crate::agent::catalog::model_settings::ModelSettings;
    use crate::agent::catalog::snapshot::CatalogSnapshot;
    use wem_agent_core::model::ModelApiKind;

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
            .create_session(AgentConfig {
                model: given.into(),
                working_dir: data_root.path().to_path_buf(),
                ..Default::default()
            })
            .expect("create session");
        let config = mgr
            .get_session(&id)
            .unwrap()
            .config_of(&crate::repo::agent_repo::main_agent_key(&id))
            .expect("主 agent 配置在表里");
        assert_eq!(config.model, stored, "建会话传入 {given:?}");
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
        .create_session(AgentConfig {
            is_global: true,
            working_dir: std::path::PathBuf::from("C:/somewhere/else"),
            ..Default::default()
        })
        .expect("create session");

    let config = mgr
        .get_session(&id)
        .unwrap()
        .config_of(&crate::repo::agent_repo::main_agent_key(&id))
        .expect("主 agent 配置在表里");
    assert!(config.is_global);
    assert_eq!(config.working_dir, assistant_dir);
    // 锚点目录确实落盘
    assert!(assistant_dir.is_dir());

    // 对照：文件夹会话 working_dir 正常保留
    let proj = mgr
        .create_session(AgentConfig {
            working_dir: std::path::PathBuf::from("."),
            ..Default::default()
        })
        .expect("create folder session");
    let proj_config = mgr
        .get_session(&proj)
        .unwrap()
        .config_of(&crate::repo::agent_repo::main_agent_key(&proj))
        .expect("主 agent 配置在表里");
    assert!(!proj_config.working_dir.as_os_str().is_empty());
}

#[tokio::test]
async fn session_keeps_tool_policy_without_materializing_the_registry() {
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let expected = vec!["read_file".to_string(), "not_installed_yet".to_string()];
    let id = mgr
        .create_session(AgentConfig {
            allowed_tools: expected.clone(),
            ..Default::default()
        })
        .expect("create session");

    let config = mgr
        .get_session(&id)
        .unwrap()
        .config_of(&crate::repo::agent_repo::main_agent_key(&id))
        .expect("主 agent 配置在表里");
    assert_eq!(config.allowed_tools, expected);
}

#[test]
fn agent_communication_tools_are_role_directional() {
    use crate::agent::tools::ToolSurface;
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let main_names = crate::agent::sessions::tool_surface::SessionToolSurface::new(
        Default::default(),
        crate::agent::AgentKind::Main,
    )
    .names(&[], &mgr.deps.tools);
    let main = crate::agent::tools::AgentToolSet::resolve(&mgr.deps.tools, &main_names, "", 0);
    assert!(main.contains("send_to_sub_agent"));
    assert!(!main.contains("send_to_main"));
    assert!(main.contains("release_agent"));
    assert!(main.contains("stop_sub_agent"));
    for name in [
        "fork_current",
        "release_agent",
        "send_to_main",
        "send_to_sub_agent",
        "stop_sub_agent",
        "spawn_agent",
    ] {
        assert!(mgr.deps.tools.get(name).is_some(), "{name} 应注册");
        assert!(
            mgr.deps
                .tools
                .get(name)
                .is_some_and(|entry| entry.source.is_none()),
            "{name} 应是运行时协议操作，不属于任何来源"
        );
    }
    assert!(
        !mgr.deps
            .tools
            .source_ids()
            .iter()
            .any(|source_id| source_id.as_str().starts_with("runtime:"))
    );

    let sub_names = crate::agent::sessions::tool_surface::SessionToolSurface::new(
        Default::default(),
        crate::agent::AgentKind::Sub,
    )
    .names(&[], &mgr.deps.tools);
    let sub = crate::agent::tools::AgentToolSet::resolve(&mgr.deps.tools, &sub_names, "sub-1", 0);
    assert!(sub.contains("send_to_main"));
    assert!(!sub.contains("send_to_sub_agent"));
    assert!(!sub.contains("release_agent"));
    assert!(
        !sub.contains("stop_sub_agent"),
        "打断别的 agent 是主 agent 的事：子 agent 只在自己的活里干活"
    );
}

/// 子 agent 继承的是一份改名前的旧白名单（会话配置持久化了当时的
/// 工具集快照，里面写的是 file_read 一类旧名）。
/// 求交前必须归一到规范名。
/// 否则旧名被字面剔除，子 agent 丢掉读文件工具。
/// 实测八个子 agent 里五个报「没有 read_file」的根因就在这里。
/// 回传通道不受白名单裁剪，在真实装配下同样要在。
#[test]
fn sub_agent_with_stale_allowlist_keeps_core_tools() {
    use crate::agent::tools::ToolSurface;
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let stale = vec!["file_read".to_string(), "file_write".to_string()];
    let names = crate::agent::sessions::tool_surface::SessionToolSurface::new(
        Default::default(),
        crate::agent::AgentKind::Sub,
    )
    .names(&stale, &mgr.deps.tools);
    let set = crate::agent::tools::AgentToolSet::resolve(&mgr.deps.tools, &names, "", 0);
    assert!(
        set.contains("read_file"),
        "旧名 file_read 应归一为 read_file"
    );
    assert!(
        set.contains("write_file"),
        "旧名 file_write 应归一为 write_file"
    );
    assert!(set.contains("send_to_main"), "回传通道始终在");
}

#[tokio::test]
async fn agent_events_are_isolated_by_explicit_subscription() {
    let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
    let a = mgr
        .create_session(AgentConfig::default())
        .expect("create session a");
    let b = mgr
        .create_session(AgentConfig::default())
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
        .create_session(AgentConfig::default())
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
        .create_session(AgentConfig::default())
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
        .create_session(AgentConfig::default())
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
        .create_session(AgentConfig::default())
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
        .create_session(AgentConfig::default())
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
        .create_session(AgentConfig::default())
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
            .create_session(AgentConfig::default())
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
        .create_session(AgentConfig::default())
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
        .create_session(AgentConfig::default())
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

/// 配置读不出来就拒绝装载（fail-closed）：行缺失与坏 JSON 两条路径都不得
/// 用 `AgentConfig::default()` 顶上，也不得留下半个会话
#[tokio::test]
async fn loading_refuses_when_agent_config_is_broken_or_missing()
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
        .create_session(AgentConfig::default())
        .expect("create session");
    assert!(
        mgr.unload_session(&id).await,
        "先卸载，让下次 load 真去读库"
    );
    let key = crate::repo::agent_repo::main_agent_key(&id);

    // 坏 JSON：读配置出错 → 拒绝装载
    {
        let conn = rusqlite::Connection::open(&path)?;
        conn.execute(
            "UPDATE agents SET config = '{ broken' WHERE id = ?1",
            [&key],
        )?;
    }
    assert!(
        !mgr.load_session(&id).await,
        "读配置出错必须拒绝装载，而不是拿默认值顶上"
    );
    assert!(mgr.get_session(&id).is_none(), "失败后不得留下会话");

    // 行缺失：同样拒绝
    {
        let conn = rusqlite::Connection::open(&path)?;
        conn.execute("DELETE FROM agents WHERE id = ?1", [&key])?;
    }
    assert!(!mgr.load_session(&id).await, "配置行缺失同样拒绝装载");
    assert!(mgr.get_session(&id).is_none(), "失败后不得留下会话");
    Ok(())
}

// ─── 文件系统只读视图（fs.list / fs.read）───────────────────

/// 一个工作目录在临时目录里的会话
fn session_in(dir: &std::path::Path) -> (SessionRegistry, String, tempfile::TempDir) {
    let (mgr, data_root) = registry_with_db();
    let id = mgr
        .create_session(AgentConfig {
            working_dir: dir.to_path_buf(),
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
