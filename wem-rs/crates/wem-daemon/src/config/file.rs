//! 配置文件的存储 — wem.json 的查找、解析、进程内快照、原子写
//!
//! 配置文件是 daemon 的资产，客户端不读它（TUI 的连接端口走 wem-layout 的默认
//! 端口，主题走自己的 tui-state.json）。形状在 wem_protocol::settings，取值规则
//! 与打码判定在 validate——都是写文件的这一端的事。提交编排在 commit。

use std::sync::{Arc, OnceLock, RwLock};

use wem_protocol::settings::Config;

static CONFIG: OnceLock<RwLock<Arc<Config>>> = OnceLock::new();

/// 读当前配置快照（首次调用从文件加载；之后返回 reload 后的最新值）
pub(crate) fn load() -> Arc<Config> {
    let cell = CONFIG.get_or_init(|| RwLock::new(Arc::new(load_initial())));
    cell.read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// 热更新构建阶段：重读配置文件并解析（不动进程内快照）。
/// 两阶段提交：read_config 成功 + reload_config 构建成功后 commit_config。
pub(crate) fn read_config() -> Result<Arc<Config>, String> {
    build_config(&read_config_value()?)
}

/// 旧键直接报错：点名旧键与它的新写法。不做兼容——旧配置静默落成空表比报错难查得多。
/// 例子必须是照抄能用的：[agent].model 与 [agent].compaction.model 的值都是
/// "<端点或路由>/<模型>" 的选择串，给一个裸模型名，用户照抄了还是解析不了
fn reject_old_keys(value: &serde_json::Value) -> Result<(), String> {
    let Some(agent) = value.get("agent") else {
        return Ok(());
    };
    if agent.get("providers").is_some() {
        return Err(
            "wem.json 的 [agent].providers 已改名为 [agent].endpoints：把 \"providers\": [...] 写成 \
             \"endpoints\": [...]，端点里的 \"wire\" 一并改成 \"protocol\"（例：\"endpoints\": \
             [{ \"id\": \"deepseek\", \"protocol\": \"responses\", ... }]）"
                .to_string(),
        );
    }
    if let Some(endpoints) = agent.get("endpoints").and_then(|e| e.as_array())
        && endpoints.iter().any(|e| e.get("wire").is_some())
    {
        return Err(
            "端点里的 \"wire\" 已改名为 \"protocol\"（值仍是 chat / responses / anthropic_messages）\
             （例：\"protocol\": \"anthropic_messages\"）"
                .to_string(),
        );
    }
    if agent
        .get("context_policy")
        .and_then(|p| p.get("compact_model"))
        .is_some()
    {
        return Err(
            "wem.json 的 context_policy.compact_model 已删除：压缩模型改配 \
             [agent].compaction.model，值写 \"<端点或路由>/<模型>\"\
             （例：\"compaction\": { \"model\": \"deepseek/cheap-1\" }；不写就用会话模型）"
                .to_string(),
        );
    }
    if agent.get("default_model").is_some() {
        return Err(
            "wem.json 的 [agent].default_model 已删除：改用 [agent].model，值写 \
             \"<端点或路由>/<模型>\"（例：\"model\": \"openai/gpt-4o\" 或 \"auto/gpt-4o\"）"
                .to_string(),
        );
    }
    if agent.get("provider").is_some() {
        return Err(
            "wem.json 的 [agent].provider 已删除：改用 [routes.<名字>] + [agent].model，\
             值写 \"<路由>/<模型>\"（例：\"routes\": { \"auto\": { \"endpoints\": \
             [\"openai\", \"gateway\"] } }，\"model\": \"auto/gpt-4o\"）"
                .to_string(),
        );
    }
    if agent.get("fallback_model").is_some() {
        return Err(
            "wem.json 的 [agent].fallback_model 已删除：换模型不再有备选字段——用 [agent].model，\
             值写 \"<端点或路由>/<模型>\"（要多试几家就在 [routes.<名字>] 里列端点，\
             值写 \"<路由>/<模型>\"）"
                .to_string(),
        );
    }
    Ok(())
}

/// 配置原文 → 可用快照（解析 + daemon 补的缺省值 + 环境变量覆盖）。写盘路径也走这里做校验：
/// 先在内存构建成功，才允许落盘——校验规则只有一份，写和读不会各判各的
pub(crate) fn build_config(value: &serde_json::Value) -> Result<Arc<Config>, String> {
    reject_old_keys(value)?;
    serde_json::from_value::<Config>(value.clone())
        .map(finalize)
        .map_err(|e| format!("配置校验失败（未写入）: {e}"))
}

/// 解析成功后的统一收尾：daemon 算的缺省值 + 环境变量覆盖（优先级最高）
fn finalize(mut config: Config) -> Arc<Config> {
    apply_runtime_defaults(&mut config);
    Arc::new(config)
}

/// 读配置文件原文为 JSON（配置界面用：保留未知字段，编辑不丢用户手写内容）
pub(crate) fn read_config_value() -> Result<serde_json::Value, String> {
    let path = wem_layout::config_path();
    let content =
        std::fs::read_to_string(&path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    serde_json::from_str(&content).map_err(|e| format!("解析 {} 失败: {e}", path.display()))
}

/// 写回配置文件：先按 Config 校验，临时文件 + rename 原子落盘
pub(crate) fn write_config_value(v: &serde_json::Value) -> Result<(), String> {
    build_config(v)?;
    let endpoints_empty = v
        .get("agent")
        .and_then(|a| a.get("endpoints"))
        .and_then(|p| p.as_array())
        .map(|a| a.is_empty())
        .unwrap_or(false);
    if endpoints_empty {
        return Err("wem.json 的 [agent].endpoints 不能为空（至少配置一个模型端点）".to_string());
    }
    let path = wem_layout::config_path();
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(parent);
    }
    write_json_atomic(&path, v)
}

/// 临时文件 + rename 原子落盘（daemon 唯一的 JSON 写盘实现；wem.json、
/// settings.json 与工作空间清单共用）。编辑器式原子保存的读端也依赖这套语义
pub(crate) fn write_json_atomic(
    path: &std::path::Path,
    value: &serde_json::Value,
) -> Result<(), String> {
    let pretty = serde_json::to_string_pretty(value).map_err(|e| format!("序列化失败: {e}"))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, pretty).map_err(|e| format!("写入临时文件失败: {e}"))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("落盘失败: {e}"))
}

/// 热更新落定阶段：替换进程内快照（磁盘那一半由调用方在这之前落）
pub(crate) fn commit_config(cfg: Arc<Config>) {
    let cell = CONFIG.get_or_init(|| RwLock::new(Arc::new(load_initial())));
    *cell.write().unwrap_or_else(|e| e.into_inner()) = cfg;
}

/// 首次加载：宽松策略——失败回退默认值（保进程可启动）
fn load_initial() -> Config {
    let config_path = wem_layout::config_path();
    let mut config = match std::fs::read_to_string(&config_path) {
        Ok(content) => match serde_json::from_str(&content) {
            Ok(c) => c,
            Err(e) => {
                tracing::warn!("配置解析失败，使用默认值: {e}");
                Config::default()
            }
        },
        Err(_) => {
            // 首次运行（或配置被删）：落一份空模板——用户至少知道配置该放
            // 哪、长什么样；供应商由设置界面补上（空 endpoints 不阻止内核启动）。
            // 键名必须是 endpoints：reject_old_keys 拒收 providers，模板若写旧名，
            // 生成的文件连一次热重载都过不了
            let template = serde_json::json!({ "agent": { "endpoints": [] } });
            if write_json_atomic(&config_path, &template).is_ok() {
                tracing::info!(
                    path = %config_path.display(),
                    "首次运行：已生成配置模板（endpoints 为空，进设置添加供应商）"
                );
            }
            Config::default()
        }
    };
    apply_runtime_defaults(&mut config);
    config
}

/// daemon 补的缺省值，然后环境变量覆盖（优先级最高）。读路径（build_config）与
/// 首次加载（load_initial）共用这一份，两条路径不会各补各的
fn apply_runtime_defaults(config: &mut Config) {
    apply_defaults(config);
    apply_env_overrides(config);
}

/// 配置文件没写的东西由 daemon 补齐。数据根是本机的约定（wem-layout），不是配置
/// 文件的形状：形状在 wem_protocol::settings，缺省值的计算留在用它的这一端。
/// 不补的话空路径会让 init 在进程当前目录建库——TUI 拉起的 daemon 和桌面端拉起
/// 的会各建各的
fn apply_defaults(config: &mut Config) {
    if config.database.path.is_empty() {
        config.database.path = wem_layout::default_db_path().to_string_lossy().into_owned();
    }
}

/// 环境变量覆盖（优先级最高）
fn apply_env_overrides(config: &mut Config) {
    if let Ok(path) = std::env::var("WEM_DB_PATH") {
        config.database.path = path;
    }
    if let Ok(model) = std::env::var("WEM_DEFAULT_MODEL") {
        // 值形状同 [agent].model：`<端点或路由>/<模型>`
        config.agent.model = model;
    }
}

#[cfg(test)]
mod tests {
    /// 每个旧键都被拒，文案点名新键；compaction 的例子写成能照抄的选择串
    /// （裸模型名在 [agent].compaction.model 里解析不了）
    #[test]
    fn old_key_messages_name_the_new_key_and_a_usable_example() {
        let cases = [
            (
                serde_json::json!({ "agent": { "providers": [] } }),
                "[agent].endpoints",
            ),
            (
                serde_json::json!({ "agent": { "endpoints": [{ "wire": "chat" }] } }),
                "\"protocol\"",
            ),
            (
                serde_json::json!({ "agent": { "context_policy": { "compact_model": "x" } } }),
                "[agent].compaction.model",
            ),
            (
                serde_json::json!({ "agent": { "default_model": "x" } }),
                "[agent].model",
            ),
            (
                serde_json::json!({ "agent": { "provider": "x" } }),
                "[routes.",
            ),
            (
                serde_json::json!({ "agent": { "fallback_model": "x" } }),
                "[agent].model",
            ),
        ];
        for (value, new_key) in cases {
            let error = super::reject_old_keys(&value).expect_err("旧键必须被拒");
            assert!(error.contains(new_key), "{value} → {error}");
        }

        let compact = super::reject_old_keys(&serde_json::json!({
            "agent": { "context_policy": { "compact_model": "cheap-1" } }
        }))
        .expect_err("compact_model 必须被拒");
        assert!(
            compact.contains("\"deepseek/cheap-1\""),
            "压缩模型的例子要与 [agent].model 同形（带端点前缀）: {compact}"
        );
    }

    /// 选择串那段文档里的示例要真能建出目录：两个端点声明同名模型（路由在它们之间
    /// failover），[agent].model 写路由、compaction.model 钉住其中一家
    #[test]
    fn the_documented_selection_example_builds_a_catalog() {
        crate::tests::init_test_data_root();
        let capabilities = serde_json::json!({
            "context_window": 128000,
            "max_output": 16384,
            "input": { "text": true, "image": true },
            "reasoning": false,
            "thinking_levels": [],
            "cost": { "input_per_million": 2.5, "output_per_million": 10.0 },
        });
        let endpoint = |id: &str, base_url: &str| {
            serde_json::json!({
                "id": id,
                "name": id,
                "base_url": base_url,
                "protocol": "chat",
                "models": [{ "id": "gpt-4o", "capabilities": capabilities }],
            })
        };
        let cfg = super::build_config(&serde_json::json!({
            "agent": {
                "model": "auto/gpt-4o",
                "endpoints": [
                    endpoint("openai", "https://api.openai.com/v1"),
                    endpoint("gateway", "https://gw.example.com/v1"),
                ],
                "routes": { "auto": { "endpoints": ["openai", "gateway"] } },
                "compaction": { "model": "gateway/gpt-4o" },
            }
        }))
        .expect("配置形状合法");

        let snapshot = wem_agent::agent::catalog::snapshot::CatalogSnapshot::build(
            &crate::config::translate::model_settings(&cfg.agent),
        );
        assert!(snapshot.is_ok(), "{:?}", snapshot.err());
    }

    /// 校验只有一份：写盘前必须先在内存构建成功，构建失败就不会碰文件
    #[test]
    fn build_config_rejects_wrong_types() {
        // 构建会补上数据根下的默认库路径，先把数据根指到临时目录
        crate::tests::init_test_data_root();
        let error = super::build_config(&serde_json::json!({ "agent": { "max_tokens": "很多" } }))
            .expect_err("max_tokens 应为数字");
        assert!(
            error.contains("配置校验失败"),
            "错误文案应说明未写入: {error}"
        );
    }

    /// 空配置取全部默认值：构建阶段不该向文件要东西
    #[test]
    fn build_config_fills_defaults() {
        crate::tests::init_test_data_root();
        let config = super::build_config(&serde_json::json!({})).expect("空配置可构建");
        assert!(config.agent.endpoints.is_empty());
        assert!(
            !config.database.path.is_empty(),
            "数据库路径有默认值（数据根下的 wem.db）"
        );
    }
}
