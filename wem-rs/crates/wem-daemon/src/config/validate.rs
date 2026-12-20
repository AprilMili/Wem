//! wem.json 里取值的合法性，与「这个值是不是打码值」——都在落盘之前判定
//!
//! 为什么在这里而不在接口层：规则属于写文件的那一端。非法输入必须在这个进程里
//! 被拦下（写进文件后连接时才炸，用户只看得到「连不上」），而形状本身（哪些字段
//! 可以写）才是两端共享的，在 wem_protocol::settings。

use wem_agent::agent::tools::ToolRegistry;
use wem_protocol::settings::{HarnessConfigTable, MASKED_KEY_PREFIX, McpServerConfig};

/// 每条规则挡什么写在它的报错文案里，用户看得见的那一份才是唯一的一份。
pub(crate) fn validate_mcp_servers(servers: &[McpServerConfig]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for server in servers {
        let name = server.name.trim();
        if name.is_empty() {
            return Err("MCP server 的名字不能为空".to_string());
        }
        if server.name.contains("__") {
            return Err(format!(
                "MCP server 名字不能含 __（工具名按 mcp__{{server}}__{{tool}} 拼）: {}",
                server.name
            ));
        }
        if server.name.contains(':') {
            return Err(format!(
                "MCP server 名字不能含 :（来源标识按 mcp:{{server}} 拼，冒号会让失败原因挂到别人的键上）: {}",
                server.name
            ));
        }
        if !seen.insert(name) {
            return Err(format!("MCP server 重名: {name}"));
        }
        match &server.url {
            Some(url) if !is_http_url(url) => {
                return Err(format!(
                    "MCP server '{name}' 的 url 必须是 http:// 或 https:// 地址: {url}"
                ));
            }
            None if server.command.trim().is_empty() => {
                return Err(format!(
                    "MCP server '{name}' 既没有 url（HTTP 形态）也没有 command（stdio 形态）"
                ));
            }
            _ => {}
        }
        for key in server.headers.keys() {
            if !is_token_name(key) {
                return Err(format!(
                    "MCP server '{name}' 的 headers 键不是合法头名: {key}"
                ));
            }
        }
        for key in server.env.keys() {
            if !is_token_name(key) {
                return Err(format!(
                    "MCP server '{name}' 的 env 键名不合法（不能为空、不能含空格或 =）: {key}"
                ));
            }
        }
    }
    Ok(())
}

/// http(s) 且带主机名——只认 scheme 不够，"https://" 后面空着照样连不上
fn is_http_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "http" | "https") {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    !authority.is_empty()
}

/// 合法名字 = RFC 9110 的 token（字母数字与 !#$%&'*+-.^_`|~）。header 名与
/// env 名共用这一条：两者都是 KEY=VALUE 里的键，空格与 = 在表单里切不开；
/// 名字与取值分开管，值在连接时按展开后的结果校验
fn is_token_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(
                    b,
                    b'!' | b'#'
                        | b'$'
                        | b'%'
                        | b'&'
                        | b'\''
                        | b'*'
                        | b'+'
                        | b'-'
                        | b'.'
                        | b'^'
                        | b'_'
                        | b'`'
                        | b'|'
                        | b'~'
                )
        })
}

// ─── 打码值 ─────────────────────────────────────────────────────

/// 是否为打码值（未修改的回传形态）。前缀是两端约定——前端把 *** 开头的值原样
/// 传回表示没改动，常量住在 wem_protocol::settings::secrets；判定只有 daemon
/// 用得上，跟打码与还原（api/methods/secrets）一起留在写文件的这一端
pub(crate) fn is_masked_key(key: &str) -> bool {
    key.starts_with(MASKED_KEY_PREFIX)
}

// ─── harness 配置 ────────────────────────────────────────────────

/// harness 配置表校验：越界与未知名当场拒，文案点名「哪个配置、哪个字段、允许范围」。
/// 只查形状与注册表可见性，不决定任何运行行为（装配在读配置的那一步）
pub(crate) fn validate_harness_configs(
    table: &HarnessConfigTable,
    registry: &ToolRegistry,
) -> Result<(), String> {
    for (name, config) in table.iter() {
        let name = name.trim();
        if name.is_empty() {
            return Err("harness 配置的名字不能为空".to_string());
        }
        if let Some(threshold) = config.compact_threshold
            && !(0.5..=0.95).contains(&threshold)
        {
            return Err(format!(
                "harness 配置「{name}」的 compact_threshold={threshold} 越界：允许 0.5–0.95"
            ));
        }
        for (field, value) in [
            ("max_tool_concurrency", config.max_tool_concurrency),
            ("sub_agent_concurrency", config.sub_agent_concurrency),
        ] {
            if let Some(value) = value
                && !(1..=32).contains(&value)
            {
                return Err(format!(
                    "harness 配置「{name}」的 {field}={value} 越界：允许 1–32"
                ));
            }
        }
        // 0 会让热区归零、压缩退化成每步都压：「没有」不该写成 0，所以 0 必拒
        if let Some(floor) = config.hot_window_floor_tokens
            && !(1_000..=100_000).contains(&floor)
        {
            return Err(format!(
                "harness 配置「{name}」的 hot_window_floor_tokens={floor} 越界：允许 1000–100000（0 会让热区归零、压缩退化成每步都压）"
            ));
        }
        if let Some(tools) = &config.tools {
            for tool in tools {
                if registry.canonicalize_names(&[tool.clone()]).is_empty() {
                    return Err(format!(
                        "harness 配置「{name}」的 tools 里「{tool}」不在注册表：必须是已注册的工具名（别名也算）"
                    ));
                }
            }
        }
        // 「没有」不写成 0：预算写 0 是笔误，不是「不限」（不限就不写这个字段）
        if config.budget_tokens == Some(0) {
            return Err(format!(
                "harness 配置「{name}」的 budget_tokens=0 不成立：不限预算就别写这个字段，要限就给一个正数"
            ));
        }
        // 空串同理：写了字段却没填内容，删掉它才是「不加角色说明」
        if let Some(prompt) = &config.prompt
            && prompt.trim().is_empty()
        {
            return Err(format!(
                "harness 配置「{name}」的 prompt 是空的：不要角色说明就别写这个字段"
            ));
        }
        if let Some(strategy) = &config.compaction_strategy
            && !wem_agent::agent::context::compaction::COMPACTION_STRATEGIES
                .contains(&strategy.as_str())
        {
            return Err(format!(
                "harness 配置「{name}」的压缩策略「{strategy}」不认识：允许 {}",
                wem_agent::agent::context::compaction::COMPACTION_STRATEGIES.join("、")
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{McpServerConfig, validate_harness_configs, validate_mcp_servers};
    use wem_agent::agent::tools::ToolRegistry;
    use wem_protocol::settings::HarnessConfigTable;

    /// 内置工具的注册表，按占位实现装配（历史查询为空、追踪与快照在内存）：
    /// 校验只看名字与规格，不执行工具
    fn tool_registry() -> ToolRegistry {
        wem_agent::agent::tools::builtin_registry(std::sync::Arc::new(
            wem_agent::agent::prompt::DefaultPrompt,
        ))
    }

    fn server(json: serde_json::Value) -> McpServerConfig {
        serde_json::from_value(json).expect("parse one mcp server")
    }

    #[test]
    fn validate_accepts_both_forms() {
        let servers = vec![
            server(serde_json::json!({
                "name": "local",
                "command": "npx",
                "args": ["-y", "x"],
                "env": { "GITHUB_TOKEN": "${T}", "LOG_LEVEL": "debug" }
            })),
            server(serde_json::json!({
                "name": "hosted",
                "url": "https://mcp.example.com/mcp",
                "headers": { "Authorization": "Bearer t", "X-Api-Key": "k" }
            })),
        ];
        assert_eq!(validate_mcp_servers(&servers), Ok(()));
    }

    /// 每条规则都要能单独报错：错误文案指名是哪个 server、哪一条不成立
    #[test]
    fn validate_rejects_illegal_servers() {
        let cases = [
            (
                serde_json::json!({ "name": "  ", "command": "npx" }),
                "名字不能为空",
            ),
            (
                serde_json::json!({ "name": "my__server", "command": "npx" }),
                "不能含 __",
            ),
            // 带冒号的名字会让 mcp:{server} 反推不出 server，失败原因挂到别人的键上
            (
                serde_json::json!({ "name": "my:server", "command": "npx" }),
                "不能含 :",
            ),
            (serde_json::json!({ "name": "empty" }), "既没有 url"),
            (
                serde_json::json!({ "name": "ftp", "url": "ftp://example.com/mcp" }),
                "必须是 http:// 或 https://",
            ),
            (
                serde_json::json!({ "name": "nohost", "url": "https://" }),
                "必须是 http:// 或 https://",
            ),
            (
                serde_json::json!({
                    "name": "bad-header",
                    "url": "https://example.com/mcp",
                    "headers": { "Bad Header": "v" }
                }),
                "不是合法头名: Bad Header",
            ),
            (
                serde_json::json!({
                    "name": "bad-env",
                    "command": "npx",
                    "env": { "TO KEN": "v" }
                }),
                "env 键名不合法（不能为空、不能含空格或 =）: TO KEN",
            ),
            (
                serde_json::json!({
                    "name": "bad-env",
                    "command": "npx",
                    "env": { "TOKEN=": "v" }
                }),
                "env 键名不合法",
            ),
            (
                serde_json::json!({
                    "name": "bad-env",
                    "command": "npx",
                    "env": { "": "v" }
                }),
                "env 键名不合法",
            ),
        ];
        for (json, expected) in cases {
            let error =
                validate_mcp_servers(&[server(json.clone())]).expect_err("非法 server 必须被拒");
            assert!(error.contains(expected), "{json} → {error}");
        }
    }

    #[test]
    fn validate_rejects_duplicated_names() {
        let duplicated = vec![
            server(serde_json::json!({ "name": "dup", "command": "npx" })),
            server(serde_json::json!({ "name": "dup", "url": "https://example.com/mcp" })),
        ];
        let error = validate_mcp_servers(&duplicated).expect_err("同名必须被拒");
        assert!(error.contains("重名: dup"), "{error}");
    }

    /// 空表 = 全部走代码里的常量：校验通过，行为不变
    #[test]
    fn empty_harness_config_table_passes() {
        let registry = tool_registry();
        assert_eq!(
            validate_harness_configs(&HarnessConfigTable::default(), &registry),
            Ok(())
        );
    }

    /// 越界的报错要点名「配置名 + 字段 + 允许范围」
    #[test]
    fn out_of_range_harness_config_fields_are_rejected_by_name() {
        let registry = tool_registry();
        let table: HarnessConfigTable = serde_json::from_value(serde_json::json!({
            "lax": { "compact_threshold": 0.99, "max_tool_concurrency": 0, "sub_agent_concurrency": 64 }
        }))
        .expect("parse harness configs");
        let error = validate_harness_configs(&table, &registry).expect_err("越界必须拒");
        assert!(error.contains("lax"), "{error}");
        assert!(error.contains("compact_threshold"), "{error}");
        assert!(error.contains("0.5–0.95"), "{error}");
    }

    /// 工具名必须在注册表里（别名也算）：写错名字当场点名
    #[test]
    fn unknown_tool_names_are_rejected_by_name() {
        let registry = tool_registry();
        let table: HarnessConfigTable = serde_json::from_value(serde_json::json!({
            "reviewer": { "tools": ["read_file", "nope"] }
        }))
        .expect("parse harness configs");
        let error = validate_harness_configs(&table, &registry).expect_err("未知名必须拒");
        assert!(
            error.contains("reviewer") && error.contains("nope"),
            "{error}"
        );
    }

    /// 重名在反序列化时就报错：serde 的 map 默认后者覆盖，静默覆盖比重名难查
    #[test]
    fn duplicate_harness_config_names_fail_to_parse() {
        let error = serde_json::from_str::<HarnessConfigTable>(r#"{"a": {}, "a": {}}"#)
            .expect_err("重名必须拒");
        assert!(error.to_string().contains("a"), "{error}");
    }

    /// 热区下限为 0 必须拒：热区归零 = 压缩退化成每步都压（「没有」不该写成 0）
    #[test]
    fn zero_hot_window_floor_is_rejected() {
        let registry = tool_registry();
        let table: HarnessConfigTable = serde_json::from_value(serde_json::json!({
            "tight": { "hot_window_floor_tokens": 0 }
        }))
        .expect("parse harness configs");
        let error = validate_harness_configs(&table, &registry).expect_err("0 必须拒");
        assert!(error.contains("tight"), "{error}");
        assert!(error.contains("hot_window_floor_tokens"), "{error}");
        assert!(error.contains("1000–100000"), "{error}");
    }

    /// 压缩策略名必须是认识的那几个：写错当场点名，并列出允许的
    #[test]
    fn unknown_compaction_strategy_is_rejected_by_name() {
        let registry = tool_registry();
        let table: HarnessConfigTable = serde_json::from_value(serde_json::json!({
            "cheap": { "compaction": "magic" }
        }))
        .expect("parse harness configs");
        let error = validate_harness_configs(&table, &registry).expect_err("未知名必须拒");
        assert!(error.contains("cheap"), "{error}");
        assert!(error.contains("magic"), "{error}");
        assert!(
            error.contains(wem_agent::agent::context::compaction::THRESHOLD_STRATEGY),
            "要点名允许的策略：{error}"
        );
    }

    /// 「没有」不写成 0 或空：预算是 0、角色说明是空串都是笔误，删掉字段才是「不加」
    #[test]
    fn zero_budget_and_empty_prompt_are_rejected() {
        let registry = tool_registry();
        let table: HarnessConfigTable = serde_json::from_value(serde_json::json!({
            "broke": { "budget_tokens": 0 }
        }))
        .expect("parse harness configs");
        let error = validate_harness_configs(&table, &registry).expect_err("预算 0 必须拒");
        assert!(error.contains("broke"), "{error}");
        assert!(error.contains("budget_tokens=0"), "{error}");

        let table: HarnessConfigTable = serde_json::from_value(serde_json::json!({
            "mute": { "prompt": "   " }
        }))
        .expect("parse harness configs");
        let error = validate_harness_configs(&table, &registry).expect_err("空 prompt 必须拒");
        assert!(error.contains("mute"), "{error}");
        assert!(error.contains("prompt"), "{error}");
    }

    /// 装得上的那一套字段：模型、工具、角色说明、预算、压缩线、压缩策略全写齐也通过
    #[test]
    fn a_fully_wired_harness_config_passes() {
        let registry = tool_registry();
        let table: HarnessConfigTable = serde_json::from_value(serde_json::json!({
            "reviewer": {
                "model": "mock-2",
                "tools": ["read_file", "grep"],
                "prompt": "只读评审：只看，不改。",
                "budget_tokens": 40000,
                "compact_threshold": 0.6,
                "compaction": "threshold"
            }
        }))
        .expect("parse harness configs");
        assert_eq!(validate_harness_configs(&table, &registry), Ok(()));
    }
}
