//! 配置文件的存储 — wem.json 的查找、解析、进程内快照、原子写
//!
//! 配置文件是 daemon 的资产，客户端不读它（TUI 的连接端口走 wem-layout 的默认
//! 端口，主题走自己的 tui-state.json）。形状在 wem_protocol::settings，取值规则
//! 与打码判定在 validate——都是写文件的这一端的事。提交编排在 commit。

use std::sync::{Arc, OnceLock, RwLock};

use wem_protocol::settings::Config;

/// 正在生效的配置快照，连同喂出它的那份文件原文。
///
/// 记着原文是为了让热重载认出「磁盘上还是这一份」：表单保存先把新配置应用进运行时、
/// 再落盘，监听随即看到自己刚写的同一份——不认就每次保存多跑一次完整重载。
#[derive(Clone)]
pub(crate) struct Applied {
    pub(crate) config: Arc<Config>,
    /// 文件原文（解析后的 JSON）；None = 文件读不出或解析不过，快照是默认值兜底
    pub(crate) source: Option<serde_json::Value>,
}

static CONFIG: OnceLock<RwLock<Applied>> = OnceLock::new();

fn cell() -> &'static RwLock<Applied> {
    CONFIG.get_or_init(|| RwLock::new(load_initial()))
}

/// 读当前配置快照（首次调用从文件加载；之后返回 reload 后的最新值）
pub(crate) fn load() -> Arc<Config> {
    cell()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .config
        .clone()
}

/// 当前快照连同喂出它的文件原文：落盘失败回滚时把上一份连同出处一起放回去
pub(crate) fn applied() -> Applied {
    cell().read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// 这份文件原文是不是正喂着当前快照（热重载认出「自己刚写下去的那份」）
pub(crate) fn is_applied(source: &serde_json::Value) -> bool {
    cell()
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .source
        .as_ref()
        == Some(source)
}

/// 热更新构建阶段：重读配置文件并解析（不动进程内快照）。
/// 两阶段提交：read_config 成功 + reload_config 构建成功后 commit_config。
/// 交回原文——提交时跟快照一起记下，下一次热重载认出同一份就不必再应用
pub(crate) fn read_config() -> Result<(serde_json::Value, Arc<Config>), String> {
    let source = read_config_value()?;
    let config = build_config(&source)?;
    Ok((source, config))
}

/// [agent].endpoints 的数组；没写或不是数组就是 None
fn endpoints_of(agent: &serde_json::Value) -> Option<&Vec<serde_json::Value>> {
    agent
        .get("endpoints")
        .and_then(|endpoints| endpoints.as_array())
}

/// 旧键直接报错：点名旧键与它的新写法。不做兼容——旧配置静默落成空表比报错难查得多。
/// 例子必须是照抄能用的：[agent].model 与 [agent].compaction.model 的值都是
/// "<端点或路由>/<模型>" 的选择串，给一个裸模型名，用户照抄了还是解析不了
fn reject_old_keys(value: &serde_json::Value) -> Result<(), String> {
    let Some(agent) = value.get("agent") else {
        return Ok(());
    };
    let endpoints = endpoints_of(agent);
    let old_thinking_switch = agent.get("thinking_enabled").is_some()
        || agent.get("reasoning_effort").is_some()
        || endpoints.is_some_and(|endpoints| {
            endpoints.iter().any(|endpoint| {
                endpoint.get("thinking_enabled").is_some()
                    || endpoint.get("reasoning_effort").is_some()
            })
        });
    if old_thinking_switch {
        return Err(
            "wem.json 的 thinking_enabled / reasoning_effort 已改名为 thinking（[agent] 与 \
             端点条目同名）：值写一个档位 off / low / medium / high（例：\"thinking\": \
             \"medium\"；端点条目里不写 = 跟随 [agent].thinking）"
                .to_string(),
        );
    }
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
    if agent.get("context_policy").is_some() {
        return Err(
            "wem.json 的 [agent].context_policy 已改名为 [agent].context（压缩线、保留尾部、\
             压不动上限与环境层开关）；tool_schema_budget 搬到 [agent] 原位（例：\"context\": \
             { \"compact_threshold\": 0.85, \"include_environment\": true }, \
             \"tool_schema_budget\": 16384）"
                .to_string(),
        );
    }
    if agent
        .get("context")
        .and_then(|context| context.get("tool_schema_budget"))
        .is_some()
    {
        return Err(
            "wem.json 的 tool_schema_budget 住在 [agent]，不在 [agent].context 里（例：\
             \"tool_schema_budget\": 16384）"
                .to_string(),
        );
    }
    if agent
        .get("harness")
        .and_then(|harness| harness.as_object())
        .is_some_and(|harness| {
            harness
                .values()
                .any(|config| config.get("compact_threshold").is_some())
        })
    {
        return Err(
            "wem.json 的 harness 配置里的 compact_threshold 已删除：预设不写压缩数字，压缩线配在 \
             [agent].context.compact_threshold（例：\"context\": { \"compact_threshold\": 0.85 }）"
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
    let (_, config) = parse_source(value).map_err(|e| format!("配置校验失败（未写入）: {e}"))?;
    Ok(finalize(config))
}

/// 文件原文 → 快照，连同喂出它的那份原文（旧键迁移之后的）。构建路径（build_config）
/// 与首次加载（load_initial）共用这一段，两条路径迁的是同一份
fn parse_source(source: &serde_json::Value) -> Result<(serde_json::Value, Config), String> {
    let mut migrated = source.clone();
    migrate_reasoning(&mut migrated)?;
    let config =
        serde_json::from_value::<Config>(migrated.clone()).map_err(|error| error.to_string())?;
    Ok((migrated, config))
}

/// 旧键 capabilities.reasoning → thinking_levels。老配置每个模型都带着它，报错会让
/// daemon 起不来，所以读的时候在内存里换掉：true 当支持 low / medium / high，
/// false 当不思考。已经写了 thinking_levels 的以它为准。迁移有痕迹：warn 一条点名
/// 换过哪些模型，文件要人自己改写；界面读到的已是新写法，经界面保存一次就落盘
fn migrate_reasoning(value: &mut serde_json::Value) -> Result<(), String> {
    let mut migrated: Vec<String> = Vec::new();
    for endpoint in endpoints_of_mut(value).into_iter().flatten() {
        let Some(models) = endpoint
            .get_mut("models")
            .and_then(|models| models.as_array_mut())
        else {
            continue;
        };
        for model in models {
            let model_id = model
                .get("id")
                .and_then(|id| id.as_str())
                .unwrap_or("(没写 id)")
                .to_string();
            let Some(capabilities) = model
                .get_mut("capabilities")
                .and_then(|capabilities| capabilities.as_object_mut())
            else {
                continue;
            };
            let Some(reasoning) = capabilities.get("reasoning") else {
                continue;
            };
            let Some(thinks) = reasoning.as_bool() else {
                return Err(format!(
                    "模型 {model_id} 的 capabilities.reasoning 不是布尔（true / false）"
                ));
            };
            let declared = capabilities
                .get("thinking_levels")
                .and_then(|levels| levels.as_array())
                .is_some_and(|levels| !levels.is_empty());
            if declared && !thinks {
                return Err(format!(
                    "模型 {model_id} 的 capabilities 自相矛盾：reasoning = false，\
                     thinking_levels 却列了档位。两个键说的是同一件事，只留 thinking_levels：\
                     支持的思考档写进去（例：\"thinking_levels\": [\"low\", \"medium\", \"high\"]），\
                     不思考写 []，并删掉 reasoning"
                ));
            }
            if !declared {
                let levels = if thinks {
                    serde_json::json!(["low", "medium", "high"])
                } else {
                    serde_json::json!([])
                };
                capabilities.insert("thinking_levels".to_string(), levels);
            }
            capabilities.remove("reasoning");
            let levels = capabilities
                .get("thinking_levels")
                .map(|levels| levels.to_string())
                .unwrap_or_default();
            migrated.push(format!("{model_id} → {levels}"));
        }
    }
    if !migrated.is_empty() {
        tracing::warn!(
            "旧键 capabilities.reasoning 已迁移为 thinking_levels，请改写 wem.json：{}",
            migrated.join("；")
        );
    }
    Ok(())
}

/// [agent].endpoints 的可变数组；没写或不是数组就是 None
fn endpoints_of_mut(value: &mut serde_json::Value) -> Option<&mut Vec<serde_json::Value>> {
    value.get_mut("agent")?.get_mut("endpoints")?.as_array_mut()
}

/// 解析成功后的统一收尾：daemon 算的缺省值 + 环境变量覆盖（优先级最高）
fn finalize(mut config: Config) -> Arc<Config> {
    apply_runtime_defaults(&mut config);
    Arc::new(config)
}

/// 读配置文件原文为 JSON（配置界面用：保留未知字段，编辑不丢用户手写内容）。
/// 旧键 capabilities.reasoning 在这里换成 thinking_levels：界面读到、写回的都是新写法
pub(crate) fn read_config_value() -> Result<serde_json::Value, String> {
    let path = wem_layout::config_path();
    let content =
        std::fs::read_to_string(&path).map_err(|e| format!("读取 {} 失败: {e}", path.display()))?;
    let mut value: serde_json::Value =
        serde_json::from_str(&content).map_err(|e| format!("解析 {} 失败: {e}", path.display()))?;
    migrate_reasoning(&mut value)?;
    Ok(value)
}

/// 写回配置文件：临时文件 + rename 原子落盘。
///
/// 不再自己校验一遍：调用方是 commit::edit_section，同一份值已经过 build_config 并在
/// 运行时应用成功（提交顺序只在那里定）。同一份值两条路各判一遍，出的是两套文案
pub(crate) fn write_config_value(v: &serde_json::Value) -> Result<(), String> {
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
///
/// 临时文件名由 tempfile 起（唯一）：几次写盘同时落到一个固定名的临时文件上时，
/// 先 rename 的那次会把别人正写的内容一起搬走，后一次 rename 找不到临时文件
pub(crate) fn write_json_atomic(
    path: &std::path::Path,
    value: &serde_json::Value,
) -> Result<(), String> {
    use std::io::Write;

    let pretty = serde_json::to_string_pretty(value).map_err(|e| format!("序列化失败: {e}"))?;
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::path::Path::new("."));
    let mut tmp =
        tempfile::NamedTempFile::new_in(dir).map_err(|e| format!("建临时文件失败: {e}"))?;
    tmp.write_all(pretty.as_bytes())
        .map_err(|e| format!("写入临时文件失败: {e}"))?;
    tmp.persist(path)
        .map_err(|e| format!("落盘失败: {}", e.error))?;
    Ok(())
}

/// 热更新落定阶段：替换进程内快照并记下出处（磁盘那一半由调用方在这之前落）
pub(crate) fn commit_config(cfg: Arc<Config>, source: Option<serde_json::Value>) {
    *cell().write().unwrap_or_else(|e| e.into_inner()) = Applied {
        config: cfg,
        source,
    };
}

/// 首次加载：宽松策略——失败回退默认值（保进程可启动）。只有真解析出一份 Config
/// 才记下原文出处（旧键迁移之后的那一份，与热重载读到的同一形态）；兜底默认值
/// 没有出处，之后文件再有事照常重载
fn load_initial() -> Applied {
    let config_path = wem_layout::config_path();
    let loaded = match std::fs::read_to_string(&config_path) {
        Ok(content) => match serde_json::from_str::<serde_json::Value>(&content) {
            Ok(source) => match parse_source(&source) {
                Ok(loaded) => Some(loaded),
                Err(e) => {
                    tracing::warn!("配置解析失败，使用默认值: {e}");
                    None
                }
            },
            Err(e) => {
                tracing::warn!("配置解析失败，使用默认值: {e}");
                None
            }
        },
        // 只有文件真的不在才写模板：文件在但读不出来（权限、被占用）或解析失败时
        // 覆盖它等于把用户写坏的那份直接抹掉，改动全丢
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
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
            None
        }
        Err(e) => {
            tracing::warn!("读取 {} 失败，使用默认值: {e}", config_path.display());
            None
        }
    };
    match loaded {
        Some((source, mut config)) => {
            apply_runtime_defaults(&mut config);
            Applied {
                config: Arc::new(config),
                source: Some(source),
            }
        }
        None => {
            let mut config = Config::default();
            apply_runtime_defaults(&mut config);
            Applied {
                config: Arc::new(config),
                source: None,
            }
        }
    }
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
                serde_json::json!({ "agent": { "context_policy": { "compact_threshold": 0.9 } } }),
                "[agent].context",
            ),
            (
                serde_json::json!({ "agent": { "context": { "tool_schema_budget": 1 } } }),
                "\"tool_schema_budget\"",
            ),
            (
                serde_json::json!({
                    "agent": { "harness": { "reviewer": { "compact_threshold": 0.6 } } }
                }),
                "[agent].context.compact_threshold",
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
            (
                serde_json::json!({ "agent": { "thinking_enabled": true } }),
                "\"thinking\": \"medium\"",
            ),
            (
                serde_json::json!({ "agent": { "reasoning_effort": "high" } }),
                "\"thinking\": \"medium\"",
            ),
            (
                serde_json::json!({ "agent": { "endpoints": [{ "thinking_enabled": false }] } }),
                "\"thinking\": \"medium\"",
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

        let policy = super::reject_old_keys(&serde_json::json!({
            "agent": { "context_policy": { "compact_threshold": 0.9 } }
        }))
        .expect_err("context_policy 必须被拒");
        assert!(
            policy.contains("tool_schema_budget"),
            "搬家文案要带上一起搬走的那个键: {policy}"
        );
    }

    /// 旧键 capabilities.reasoning 读的时候换成 thinking_levels：true 当支持全部档、
    /// false 当不思考；已经写了 thinking_levels 的以它为准。两个键对不上（说不思考却
    /// 列了档）才报错点名
    #[test]
    fn legacy_reasoning_is_migrated_into_thinking_levels() {
        let model = |id: &str, extra: serde_json::Value| {
            let mut capabilities = serde_json::json!({
                "context_window": 128000,
                "max_output": 16384,
                "input": { "text": true, "image": false },
                "cost": {},
            });
            capabilities
                .as_object_mut()
                .expect("json! 字面量是对象")
                .extend(extra.as_object().expect("json! 字面量是对象").clone());
            serde_json::json!({ "id": id, "capabilities": capabilities })
        };
        let migrated_levels = |models: Vec<serde_json::Value>| {
            let mut value = serde_json::json!({ "agent": { "endpoints": [{ "models": models }] } });
            super::migrate_reasoning(&mut value).map(|()| {
                value["agent"]["endpoints"][0]["models"]
                    .as_array()
                    .expect("models 是数组")
                    .iter()
                    .map(|model| model["capabilities"]["thinking_levels"].clone())
                    .collect::<Vec<_>>()
            })
        };

        let migrated = migrated_levels(vec![
            model("thinks", serde_json::json!({ "reasoning": true })),
            model("quiet", serde_json::json!({ "reasoning": false })),
            // 新旧都写了、意思一致：以 thinking_levels 为准
            model(
                "picky",
                serde_json::json!({ "reasoning": true, "thinking_levels": ["high"] }),
            ),
            model(
                "silent",
                serde_json::json!({ "reasoning": false, "thinking_levels": [] }),
            ),
            // 新写法：不动
            model("fresh", serde_json::json!({ "thinking_levels": ["low"] })),
        ])
        .expect("意思一致的不报错");
        assert_eq!(
            migrated,
            vec![
                serde_json::json!(["low", "medium", "high"]),
                serde_json::json!([]),
                serde_json::json!(["high"]),
                serde_json::json!([]),
                serde_json::json!(["low"]),
            ]
        );

        let conflict = migrated_levels(vec![model(
            "liar",
            serde_json::json!({ "reasoning": false, "thinking_levels": ["high"] }),
        )])
        .expect_err("说不思考却列了档");
        assert!(conflict.contains("liar"), "{conflict}");
        assert!(conflict.contains("thinking_levels"), "{conflict}");

        // 迁移后的原文不再带旧键：界面读到的、写回的都是新写法
        let mut raw = serde_json::json!({
            "agent": { "endpoints": [{ "models": [model("m", serde_json::json!({ "reasoning": true }))] }] }
        });
        super::migrate_reasoning(&mut raw).expect("迁移");
        assert!(
            raw["agent"]["endpoints"][0]["models"][0]["capabilities"]
                .get("reasoning")
                .is_none()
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

    /// 原子写覆盖已存在的文件（Windows 上 rename 到已有文件也得成功），
    /// 临时文件不留
    #[test]
    fn write_json_atomic_replaces_an_existing_file_and_leaves_no_temp() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let path = dir.path().join("wem.json");

        super::write_json_atomic(&path, &serde_json::json!({ "a": 1 })).expect("第一次写");
        super::write_json_atomic(&path, &serde_json::json!({ "a": 2 })).expect("覆盖写");

        let text = std::fs::read_to_string(&path).expect("读回");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&text).unwrap(),
            serde_json::json!({ "a": 2 })
        );
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["wem.json"], "临时文件不许留在目录里");
    }
}
