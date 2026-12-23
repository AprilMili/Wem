//! 配置提交编排 — 构建、应用、落盘三者的先后顺序只在这里定。
//!
//! 配置热重载（config/watch）与 RPC 写配置（agent.config.write / audio.config.write）
//! 共用这一份提交语义，几条路径不会各写一遍而漂移。

use std::sync::{Arc, Mutex, MutexGuard};

use wem_protocol::settings::{Config, McpServerConfig};

use super::file::{
    applied, build_config, commit_config, is_applied, read_config, read_config_value,
    write_config_value,
};
use crate::DaemonState;

/// 配置提交的串行化。一次提交是「换运行时 → 换进程内快照」两段，两个写者
/// （表单保存与文件监听的热重载）交错进来会落成「运行时是 A、快照是 B」；
/// 表单保存还要连「读全文 → 写全文」一起握住，否则两边各读一份旧全文，
/// 后写的那个把先写的那一段覆盖掉。锁里只有同步代码，没有 await
static COMMIT: Mutex<()> = Mutex::new(());

/// 拿提交锁。中毒也照拿：持锁那一段只换运行时与换快照，中途 panic 不会在配置里
/// 留下半个值
fn lock_commit() -> MutexGuard<'static, ()> {
    COMMIT.lock().unwrap_or_else(|error| error.into_inner())
}

/// 两阶段提交的落定阶段（调用方须持提交锁）：reload 先构建（构建全成才换
/// 运行时），成功后才换进程内的快照句柄。
///
/// MCP 对齐不在这条链上：它要把连接与发现的账付完（挂死的端点各占一个上界，
/// 见 wem-agent 的 mcp），所以只把新的 server 列表投给后台循环就返回。结果的
/// 去处不变——注册表的来源失败表，agent.mcp.status 与 source_get 读它
fn apply_locked(
    state: &DaemonState,
    cfg: Arc<Config>,
    source: Option<serde_json::Value>,
) -> Result<wem_agent::agent::sessions::ReloadSummary, String> {
    let model = super::translate::model_settings(&cfg.agent);
    let settings = super::translate::session_settings(&cfg.agent);
    // 上下文管理器配置的范围与 harness 配置的合法性都在换运行时之前判：越界的值
    // 不让它进任何会话（写盘路径与热重载共用这里，一次校验两条入口都覆盖）
    super::validate::validate_context_config(&cfg.agent.context)?;
    // harness 配置的合法性在换运行时之前判：越界/未知名不让它进任何新会话
    //（写盘路径与热重载共用这里，一次校验两条入口都覆盖）
    super::validate::validate_harness_configs(
        &cfg.agent.harness,
        &state.session_manager.tool_registry(),
    )?;
    let summary = state.session_manager.reload(&model, &settings)?;
    state
        .mcp_align
        .request(&super::translate::mcp_servers(&cfg.agent.mcp_servers));
    commit_config(cfg, source);
    Ok(summary)
}

/// 从磁盘重读并落定（热重载入口）。读文件也在锁里：读到的一定是某次保存写完
/// 之后的全文，不会和表单保存的半途状态交错
///
/// 交回 None = 磁盘上还是正喂着当前快照的那一份（表单保存刚落下去的内容）：监听
/// 随即看到自己刚写的文件，不必把同一份再应用一遍
pub(crate) fn reload_from_disk(
    state: &DaemonState,
) -> Result<Option<wem_agent::agent::sessions::ReloadSummary>, String> {
    let _guard = lock_commit();
    let (source, cfg) = read_config()?;
    if is_applied(&source) {
        return Ok(None);
    }
    apply_locked(state, cfg, Some(source)).map(Some)
}

/// 配置界面写路径的唯一实现：读全文 → 改一个段 → 构建并应用 → 落盘。
///
/// 两条 RPC（agent.config.write / audio.config.write）与它们各自的表单语义
/// 只差「改哪一段」，提交顺序必须共用这一份：
/// 1. 先构建并应用（reload 构建全成才换运行时）——失败就地返回，磁盘没动过；
/// 2. 再落盘——失败把运行时回滚回去，磁盘与内存不能各说一套。
///
/// 闭包拿旧段（还原打码 key 用）与新段（待写内容）自己改；段内容不合法就
/// 返回 Err——退回时磁盘和运行时都还是旧的。
pub(crate) fn edit_section<F>(
    state: &DaemonState,
    section: &str,
    edit: F,
) -> Result<(Arc<Config>, wem_agent::agent::sessions::ReloadSummary), String>
where
    F: FnOnce(&serde_json::Value, &mut serde_json::Value) -> Result<(), String>,
{
    // 从读全文到写回全文是一段：两个表单同时保存（模型段、语音段）各读一份旧
    // 全文的话，后写的那个会把前一个的改动抹掉
    let _guard = lock_commit();
    let mut full = read_config_value()?;
    let Some(object) = full.as_object_mut() else {
        return Err("配置文件根必须是 JSON 对象".into());
    };
    let old = object
        .get(section)
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let mut new = old.clone();
    edit(&old, &mut new)?;
    object.insert(section.to_string(), new);

    let previous = applied();
    let cfg = build_config(&full)?;
    let summary = apply_locked(state, cfg.clone(), Some(full.clone()))?;
    if let Err(error) = write_config_value(&full) {
        if let Err(rollback) = apply_locked(state, previous.config, previous.source) {
            tracing::error!("配置落盘失败后回滚运行时也失败: {rollback}");
        }
        return Err(error);
    }
    Ok((cfg, summary))
}

/// 写入 agent.mcp_servers 这一节：只替换这一节的值，段里其它字段（endpoints、
/// hooks、手写注释…）原样保留。非法的 server 列表在这里退回并给出人话原因，
/// 不走到落盘——写进文件后连接时才炸，用户只看得到「连不上」
pub(crate) fn set_mcp_servers(
    section: &mut serde_json::Value,
    servers: &serde_json::Value,
) -> Result<(), String> {
    let parsed: Vec<McpServerConfig> = serde_json::from_value(servers.clone())
        .map_err(|e| format!("mcp_servers 格式不正确（未写入）: {e}"))?;
    super::validate::validate_mcp_servers(&parsed)?;
    section["mcp_servers"] = servers.clone();
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc as std_mpsc};
    use std::time::Duration;

    use super::*;
    use crate::tests::hub_with_db;

    /// 本模块的用例都改同一份 wem.json（数据根是进程级的）：串行，免得互相覆盖
    fn lock_config_file() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// 提交用的状态：内存会话表 + MCP 投递端（对齐循环要 tokio 运行时）
    async fn daemon_state(home: &std::path::Path) -> Arc<DaemonState> {
        let sessions = hub_with_db(home);
        Arc::new(DaemonState {
            mcp_align: crate::mcp_align::McpAligner::spawn(
                Arc::new(wem_agent::agent::tools::McpRegistry::new()),
                sessions.tool_registry(),
            ),
            session_manager: sessions,
        })
    }

    /// 一份配置的提交不能被另一份插进来：表单保存期间到达的热重载排在它后面，
    /// 不会出现「运行时换了一半、快照换了另一半」
    #[tokio::test]
    async fn a_save_and_a_reload_do_not_interleave() {
        let _serial = lock_config_file();
        crate::tests::init_test_data_root();
        let path = wem_layout::config_path();
        assert!(
            path.starts_with(wem_layout::data_root()),
            "用例只写测试数据根里的配置，不碰真实配置: {}",
            path.display()
        );
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("建配置目录");
        }
        // 一份最小配置：端点为空，所以在应用那一步就被拒；这里只借它走完
        // 锁里的「读全文 → 改段 → 应用」那一段
        std::fs::write(&path, r#"{"agent":{"endpoints":[]}}"#).expect("写测试配置");
        let home = tempfile::tempdir().unwrap();
        let state = daemon_state(home.path()).await;

        let (inside_tx, inside_rx) = std_mpsc::channel::<()>();
        let (release_tx, release_rx) = std_mpsc::channel::<()>();
        let saving = {
            let state = Arc::clone(&state);
            tokio::task::spawn_blocking(move || {
                edit_section(&state, "agent", |_, _| {
                    inside_tx.send(()).expect("主线程还在等");
                    release_rx.recv().expect("主线程放行");
                    Ok(())
                })
            })
        };
        inside_rx.recv().expect("保存已进入提交");

        let (reloaded_tx, reloaded_rx) = std_mpsc::channel::<()>();
        let reloading = {
            let state = Arc::clone(&state);
            tokio::task::spawn_blocking(move || {
                let _ = reload_from_disk(&state);
                let _ = reloaded_tx.send(());
            })
        };
        assert!(
            reloaded_rx
                .recv_timeout(Duration::from_millis(100))
                .is_err(),
            "保存还握着提交锁：热重载不该已经过去"
        );

        release_tx.send(()).expect("放行保存");
        let saved = tokio::time::timeout(Duration::from_secs(5), saving)
            .await
            .expect("保存应结束")
            .expect("不 panic");
        assert!(saved.is_err(), "端点为空，应用那一步就该拒");
        reloaded_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("保存放锁之后热重载落定");
        tokio::time::timeout(Duration::from_secs(5), reloading)
            .await
            .expect("热重载应结束")
            .expect("不 panic");
    }

    /// 表单保存先把新配置应用进运行时、再落盘；监听随即读回同一份文件，认出它
    /// 就是正在生效的那份，不再应用一遍（否则每次保存都多跑一次完整重载）
    #[tokio::test]
    async fn a_reload_of_what_was_just_saved_is_skipped() {
        let _serial = lock_config_file();
        crate::tests::init_test_data_root();
        let path = wem_layout::config_path();
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("建配置目录");
        }
        let file = serde_json::json!({
            "agent": {
                "model": "mock/m1",
                "endpoints": [{
                    "id": "mock",
                    "name": "Mock",
                    "base_url": "https://mock.example.com/v1",
                    "protocol": "chat",
                    "models": [{
                        "id": "m1",
                        "capabilities": {
                            "context_window": 100_000,
                            "max_output": 4_096,
                            "input": { "text": true, "image": false },
                            "thinking_levels": [],
                            "cost": { "input_per_million": 1.0, "output_per_million": 2.0 },
                        }
                    }]
                }]
            }
        });
        std::fs::write(&path, serde_json::to_string_pretty(&file).unwrap()).expect("写测试配置");
        let home = tempfile::tempdir().unwrap();
        let state = daemon_state(home.path()).await;

        edit_section(&state, "agent", |_, _| Ok(())).expect("保存这一份");
        assert!(
            reload_from_disk(&state).expect("重载不报错").is_none(),
            "磁盘上就是刚应用的那一份：不再应用一次"
        );

        // 手改一份不一样的：热重载要真应用，应用完再读同一份又跳过
        let mut changed = file.clone();
        changed["agent"]["max_tokens"] = serde_json::json!(2048);
        std::fs::write(&path, serde_json::to_string_pretty(&changed).unwrap()).expect("手改配置");
        assert!(
            reload_from_disk(&state).expect("重载不报错").is_some(),
            "换了一份就要应用"
        );
        assert!(
            reload_from_disk(&state).expect("重载不报错").is_none(),
            "应用之后同一份再读还是跳过"
        );
    }

    /// 写 mcp 一节只动这一节：段里别的字段原值保留
    #[test]
    fn set_mcp_servers_replaces_only_that_section() {
        let mut section = serde_json::json!({
            "model": "m",
            "endpoints": [{ "id": "p" }],
            "hooks": [{ "event": "x" }],
        });
        let servers = serde_json::json!([
            { "name": "local", "command": "npx", "args": ["-y", "server"] },
            {
                "name": "hosted",
                "url": "https://mcp.example.com/mcp",
                "headers": { "Authorization": "Bearer ${MCP_TOKEN}" }
            }
        ]);

        super::set_mcp_servers(&mut section, &servers).expect("合法 server 列表");

        assert_eq!(
            section,
            serde_json::json!({
                "model": "m",
                "endpoints": [{ "id": "p" }],
                "hooks": [{ "event": "x" }],
                "mcp_servers": servers,
            })
        );
    }

    /// 非法输入退回，段内容一个字都不改
    #[test]
    fn set_mcp_servers_rejects_illegal_input_without_touching_the_section() {
        let mut section = serde_json::json!({ "endpoints": [] });
        let before = section.clone();

        let error = super::set_mcp_servers(
            &mut section,
            &serde_json::json!([{ "name": "a__b", "command": "npx" }]),
        )
        .expect_err("名字含 __ 必须被拒");
        assert!(error.contains("不能含 __"), "{error}");
        assert_eq!(section, before);

        let error = super::set_mcp_servers(&mut section, &serde_json::json!({ "name": "x" }))
            .expect_err("不是数组必须被拒");
        assert!(error.contains("mcp_servers 格式不正确"), "{error}");
        assert_eq!(section, before);
    }
}
