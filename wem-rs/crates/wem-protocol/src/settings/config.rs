//! wem.json 的顶层形状：数据库、agent 段、语音段

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use super::audio::AudioConfig;
use super::context::{ContextLimits, ContextPolicy};
use super::hook::HookConfig;
use super::mcp::McpServerConfig;
use super::provider::EndpointInfo;

/// 顶层配置
#[derive(Debug, Deserialize, Default)]
#[serde(default)]
pub struct Config {
    pub database: DatabaseConfig,
    pub agent: AgentSettings,
    /// 语音识别（ASR）provider 配置（audio 段；缺省无语音能力）
    pub audio: AudioConfig,
}

/// 数据库路径
// 缺省是空串：数据根是本机的约定（wem-layout），不是配置文件的形状。空路径由 daemon
// 解析后补成数据根下的 wem.db（config/file 的 apply_defaults），所以配置文件不写
// database.path 也照样落在同一个库上
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct DatabaseConfig {
    pub path: String,
}

fn default_idle_timeout_secs() -> u64 {
    300
}

/// 一套 harness 配置：这次装配要什么样的 agent。字段全可缺省，缺省 = 代码里的常量——
/// 不写 harness 段就是今天的行为。它是 RuntimeDeps 的具名预设：装配时被翻成
/// 那几个逐 agent 参数，只在会话开始时生效，中途不换（前缀缓存）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct HarnessConfig {
    /// 模型名（缺省 = 跟主 agent 用同一个）。必须是已注册的模型
    #[serde(default)]
    pub model: Option<String>,
    /// 工具名单（缺省 = 继承主 agent 的可用范围）。名字必须是注册表里的规范名或别名，
    /// 且落在主 agent 的可用范围之内——子 agent 只能是主 agent 的子集
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    /// 角色说明：接在子 agent 的身份段之后进 system（缺省 = 只留身份段）
    #[serde(default)]
    pub prompt: Option<String>,
    /// 单次 Run 的 token 预算（缺省 = 跟主 agent 一样）。不能超过主 agent 的
    #[serde(default)]
    pub budget_tokens: Option<u64>,
    /// 压缩线：占上下文窗口的比例，越线起后台摘要
    #[serde(default)]
    pub compact_threshold: Option<f32>,
    /// 压缩策略名（缺省 = core 的阈值策略；今天只有 "threshold"）
    #[serde(default)]
    pub compaction: Option<String>,
    /// 热区下限（token）：压缩后保留的最近窗口不小于它
    #[serde(default)]
    pub hot_window_floor_tokens: Option<u32>,
    /// 一批工具调用的并发上限
    #[serde(default)]
    pub max_tool_concurrency: Option<usize>,
    /// 子 agent 并发上限
    #[serde(default)]
    pub sub_agent_concurrency: Option<usize>,
}

/// harness 配置表：配置名 → 一套配置。重名在反序列化时就报错——serde 的 map
/// 对重复键默认后者覆盖，静默覆盖比重名报错难查得多
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HarnessConfigTable(pub BTreeMap<String, HarnessConfig>);

impl HarnessConfigTable {
    pub fn iter(&self) -> impl Iterator<Item = (&String, &HarnessConfig)> {
        self.0.iter()
    }
}

impl<'de> Deserialize<'de> for HarnessConfigTable {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde::de::{Error, MapAccess, Visitor};

        struct TableVisitor;

        impl<'de> Visitor<'de> for TableVisitor {
            type Value = HarnessConfigTable;

            fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
                formatter.write_str("harness 配置的名字到一套 harness 配置的映射")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut table = BTreeMap::new();
                while let Some((name, config)) = map.next_entry::<String, HarnessConfig>()? {
                    if table.contains_key(&name) {
                        return Err(A::Error::custom(format!("harness 配置名字重复：{name}")));
                    }
                    table.insert(name, config);
                }
                Ok(HarnessConfigTable(table))
            }
        }

        deserializer.deserialize_map(TableVisitor)
    }
}

/// 一条具名路由：它包住哪些端点、按什么顺序试（数组顺序就是试的顺序）
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct RouteConfig {
    pub endpoints: Vec<String>,
}

/// 压缩这一路的配置：`model` 与 `[agent].model` 同一种写法
/// （`<endpoint>/<model-id>`）；缺省 = 沿用会话模型
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct CompactionConfig {
    #[serde(default)]
    pub model: Option<String>,
}

/// Agent 子系统配置（模型路由 + 工具 + hooks + MCP）——全局层。
/// 两级配置模型：全局（本 struct，wem.json 的 agent 段）给默认值，
/// 局域（providers[] 的 EndpointInfo）同名字段优先覆盖，
/// 合并点在 wem-agent 的 agent/endpoints（build_registry）
#[derive(Debug, Deserialize)]
#[serde(default)]
pub struct AgentSettings {
    /// 默认走哪一路：`<endpoint>/<model-id>`（`<endpoint>` 位可以写端点 id 或
    /// `[routes]` 里的路由名）。空串 = 没配
    pub model: String,
    /// 具名路由：`[routes.auto] = { "endpoints": ["deepseek", "openai"] }`，
    /// 数组顺序就是试的顺序（一家失败换下一家）
    #[serde(default)]
    pub routes: HashMap<String, RouteConfig>,
    /// 压缩这一路的配置（缺省 = 沿用会话模型）
    #[serde(default)]
    pub compaction: CompactionConfig,
    /// 默认模型（必须存在于某 provider 的 models 中）
    pub default_model: String,
    /// 走哪个供应商：`"auto"` = 在各家之间自动选（一家失败换下一家，装配时交的是
    /// 一个自动路由的 Provider 实现）；某个端点 id（如 `"openai"`）= 固定那一家；
    /// 缺省 = 由 `default_model` 找到声明它的端点
    #[serde(default)]
    pub provider: Option<String>,
    /// 最大输出 token（全局默认；provider 可用 max_tokens 覆盖）
    pub max_tokens: u32,
    /// 主 agent 名下的子 agent 池上限（待机 + 休眠都算；到顶新建需先释放；默认 10）
    pub max_sub_agents: usize,
    /// 空闲多久释放内存（秒）：子 agent 空闲休眠与会话闲置卸载共用；默认 300
    #[serde(default = "default_idle_timeout_secs")]
    pub idle_timeout_secs: u64,
    /// 采样温度（全局默认；provider 可用 temperature 覆盖）
    pub temperature: f32,
    /// shell 可执行文件覆盖（如 "pwsh"、"bash"、"cmd"；缺省 = Windows 的
    /// powershell / Unix 的 sh）。按解释器家族选择启动模板和语法提示；
    /// 变更需重启 daemon。
    #[serde(default)]
    pub shell: Option<String>,
    /// 容灾备选模型（主模型重试耗尽后切它重试一次；缺省 = 无备选）。
    /// 代理经标准环境变量（HTTP_PROXY/HTTPS_PROXY/ALL_PROXY）自动生效
    #[serde(default)]
    pub fallback_model: Option<String>,
    /// 单次 Run 的 input+output 累计硬上限；缺省 = 不限。
    /// 上下文窗口额度由 context_limits 单独控制。
    #[serde(default)]
    pub budget_tokens: Option<u64>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub thinking_enabled: Option<bool>,
    #[serde(default)]
    pub thinking_budget: Option<u32>,
    /// 全局 HTTP headers（provider 的 http_headers 同名字段优先）
    pub custom_headers: HashMap<String, String>,
    #[serde(default)]
    pub mcp_servers: Vec<McpServerConfig>,
    /// 生命周期 hooks
    #[serde(default)]
    pub hooks: Vec<HookConfig>,
    /// 多端点配置（[agent].endpoints；空 = 装配报错）
    #[serde(default)]
    pub endpoints: Vec<EndpointInfo>,
    /// 主/子 Agent 的上下文额度；未设置时跟随模型窗口。
    #[serde(default)]
    pub context_limits: ContextLimits,
    /// 上下文策略全局默认（AgentConfig.context_policy 可按 agent 覆盖）
    #[serde(default)]
    pub context_policy: ContextPolicy,
    /// harness 配置表（缺省 = 空表 = 全部走代码里的常量）
    #[serde(default)]
    pub harness: HarnessConfigTable,
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            model: String::new(),
            routes: HashMap::new(),
            compaction: CompactionConfig::default(),
            default_model: String::new(),
            provider: None,
            max_tokens: 16384,
            max_sub_agents: 10,
            idle_timeout_secs: 300,
            temperature: 0.3,
            shell: None,
            fallback_model: None,
            budget_tokens: None,
            reasoning_effort: None,
            thinking_enabled: None,
            thinking_budget: None,
            custom_headers: HashMap::new(),
            mcp_servers: Vec::new(),
            hooks: Vec::new(),
            endpoints: Vec::new(),
            context_limits: ContextLimits::default(),
            context_policy: ContextPolicy::default(),
            harness: HarnessConfigTable::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, McpServerConfig};

    #[test]
    fn context_limits_are_optional_and_role_specific() {
        let config: Config = serde_json::from_str(
            r#"{
                "agent": {
                    "context_limits": {
                        "main_max_tokens": 200000,
                        "sub_agent_max_tokens": 100000
                    }
                }
            }"#,
        )
        .expect("parse context limits");

        assert_eq!(config.agent.context_limits.main_max_tokens, Some(200_000));
        assert_eq!(
            config.agent.context_limits.sub_agent_max_tokens,
            Some(100_000)
        );
    }

    #[test]
    fn missing_context_limits_follow_the_model_window() {
        let config: Config = serde_json::from_str("{}").expect("parse defaults");

        assert_eq!(config.agent.context_limits.main_max_tokens, None);
        assert_eq!(config.agent.context_limits.sub_agent_max_tokens, None);
    }

    /// 配置文件里的键就是 `harness`：它是形状的一部分，改名要在这里变红
    #[test]
    fn harness_configs_are_keyed_under_the_harness_field() {
        let config: Config = serde_json::from_str(
            r#"{
                "agent": {
                    "harness": {
                        "reviewer": { "tools": ["read_file", "grep"] }
                    }
                }
            }"#,
        )
        .expect("parse harness configs");

        let names: Vec<&str> = config
            .agent
            .harness
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(names, vec!["reviewer"]);
        assert_eq!(
            config.agent.harness.0["reviewer"].tools,
            Some(vec!["read_file".to_string(), "grep".to_string()])
        );
    }

    #[test]
    fn mcp_http_headers_are_optional_and_parsed() {
        let config: Config = serde_json::from_str(
            r#"{
                "agent": {
                    "mcp_servers": [
                        {
                            "name": "hosted",
                            "url": "https://mcp.example.com/mcp",
                            "headers": { "Authorization": "Bearer ${MCP_TOKEN}" }
                        },
                        { "name": "local", "command": "npx" }
                    ]
                }
            }"#,
        )
        .expect("parse mcp servers");

        let servers: &Vec<McpServerConfig> = &config.agent.mcp_servers;
        assert_eq!(
            servers[0].headers,
            [(
                "Authorization".to_string(),
                "Bearer ${MCP_TOKEN}".to_string()
            )]
            .into_iter()
            .collect()
        );
        // 没写 headers 的老配置照旧解析
        assert!(servers[1].headers.is_empty());
    }
}
