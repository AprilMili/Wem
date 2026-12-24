//! wem.json 的顶层形状：数据库、agent 段、语音段

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use super::audio_config::AudioConfig;
use super::context_limits::ContextLimits;
use super::context_manager_config::ContextManagerConfig;
use super::hook::HookConfig;
use super::mcp_server::McpServerConfig;
use super::provider::{EndpointInfo, ThinkingLevelConfig};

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

fn default_tool_schema_budget_tokens() -> u32 {
    16_384
}

/// 思考档位的全局缺省：不思考之外总得有一档，取中间那档
fn default_thinking() -> ThinkingLevelConfig {
    ThinkingLevelConfig::Medium
}

/// 一套 harness 配置：这次装配要什么样的 agent。字段全可缺省，缺省 = 代码里的常量——
/// 不写 harness 段就是今天的行为。它是组件集的具名预设：装配时被翻成
/// 那几个逐 agent 参数，只在会话开始时生效，中途不换（前缀缓存）。
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct HarnessConfig {
    /// 模型名（缺省 = 跟主 agent 用同一个）。必须是已注册的模型
    #[serde(default)]
    pub model: Option<String>,
    /// 思考档位（缺省 = 跟主 agent 一样）。不参与「只能更紧」：要的档模型不支持时
    /// 照常夹到最近的可用档，夹过的事实进名册与自检
    #[serde(default)]
    pub thinking: Option<ThinkingLevelConfig>,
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
/// 合并点在 wem-agent 的 agent/catalog（build_catalog）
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

    /// 最大输出 token（全局默认；provider 可用 max_tokens 覆盖）
    pub max_tokens: u32,
    /// 主 agent 名下的子 agent 池上限（待机 + 休眠都算；到顶新建需先释放；默认 20）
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

    /// 单次 Run 的 input+output 累计硬上限；缺省 = 不限。
    /// 上下文窗口额度由 context_limits 单独控制。
    #[serde(default)]
    pub budget_tokens: Option<u64>,
    /// 思考档位的全局默认（缺省 medium）：会话、模型、端点都没指定时用它。
    /// 写了模型不支持的档不算错：生效时向上夹到最近的可用档，夹过的事实进名册与自检
    #[serde(default = "default_thinking")]
    pub thinking: ThinkingLevelConfig,
    /// 思考预算 token 的全局默认（Anthropic 协议用；端点同名覆盖）。
    /// 不写就按档位取默认表：low 2048、medium 8192、high 16384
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
    /// 上下文管理器的配置：压缩线、保留尾部、压不动上限与环境层开关。每个 agent 的
    /// 上下文管理器出生时拿一份；热重载经内核的 reconfigure 推给已在内存里的
    #[serde(default)]
    pub context: ContextManagerConfig,
    /// Tool schema 的软预算。核心工具不受它影响；可选来源超限时延迟暴露。
    ///
    /// 防的是可选来源（MCP）的工具声明无上界地进每一步请求：声明按
    /// estimate_tools 估 token，与上下文占用同一把尺子，多占的就从对话窗口里扣。
    /// 数字依据：内置 15 个工具整套声明实测估 2_741 token，16_384 是给它之外
    /// 留出约五倍于内置量的可选来源空间；没有这个界，挂几十个工具的 server
    /// 每步都要付它的声明。超出的来源整组推迟（仍能在来源清单里看到，腾出
    /// 预算后下一步进声明面）；0 = 不限
    #[serde(
        default = "default_tool_schema_budget_tokens",
        rename = "tool_schema_budget"
    )]
    pub tool_schema_budget_tokens: u32,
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

            max_tokens: 16384,
            max_sub_agents: 20,
            idle_timeout_secs: 300,
            temperature: 0.3,
            shell: None,

            budget_tokens: None,
            thinking: default_thinking(),
            thinking_budget: None,
            custom_headers: HashMap::new(),
            mcp_servers: Vec::new(),
            hooks: Vec::new(),
            endpoints: Vec::new(),
            context_limits: ContextLimits::default(),
            context: ContextManagerConfig::default(),
            tool_schema_budget_tokens: default_tool_schema_budget_tokens(),
            harness: HarnessConfigTable::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, ContextManagerConfig, McpServerConfig};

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

    /// 配置文件的键就是 `context` 与 `tool_schema_budget`：前者是上下文管理器
    /// 那一段，后者留在 [agent] 原位——改名要在这里变红
    #[test]
    fn context_section_and_tool_schema_budget_keep_their_keys() {
        let config: Config = serde_json::from_str(
            r#"{
                "agent": {
                    "context": { "compact_threshold": 0.7, "include_environment": false },
                    "tool_schema_budget": 4096
                }
            }"#,
        )
        .expect("parse context config");

        assert_eq!(
            config.agent.context,
            ContextManagerConfig {
                compact_threshold: 0.7,
                include_environment: false,
                ..ContextManagerConfig::default()
            }
        );
        assert_eq!(config.agent.tool_schema_budget_tokens, 4096);

        let defaults = Config::default();
        assert_eq!(defaults.agent.context, ContextManagerConfig::default());
        assert_eq!(defaults.agent.tool_schema_budget_tokens, 16_384);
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
