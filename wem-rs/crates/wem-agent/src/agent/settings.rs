//! AgentSettings — 全局 agent 配置里内核要用的那部分。
//!
//! 配置文件的形状（[agent] 段、顶层 database 与 audio）在 wem-protocol 的
//! settings，前端照它渲染表单；daemon 读文件，装配时把这一段转成这里的一份，
//! 之后内核只认自己这套词（端点在内核眼里就是 endpoint 的 EndpointInfo）。

use std::collections::HashMap;

use crate::agent::AgentKind;
use crate::agent::context::ContextPolicy;
use crate::agent::endpoints::EndpointInfo;
use crate::agent::harness::HarnessConfigTable;
use crate::agent::hook::HookConfig;

/// 一条具名路由：包住哪些端点、按什么顺序试（数组顺序就是试的顺序）
#[derive(Debug, Clone, Default)]
pub struct RouteConfig {
    pub endpoints: Vec<String>,
}

/// 压缩这一路的配置：`model` 与 `[agent].model` 同一种写法（`<endpoint>/<model-id>`），
/// 缺省 = 沿用会话模型
#[derive(Debug, Clone, Default)]
pub struct CompactionConfig {
    pub model: Option<String>,
}

/// Agent 子系统配置（模型路由 + 工具 + hooks）——全局层。
/// 两级配置模型：全局（本 struct）给默认值，局域（providers[] 的 EndpointInfo）
/// 同名字段优先覆盖，合并点在 agent/endpoints 的 build_registry
#[derive(Debug, Clone)]
pub struct AgentSettings {
    /// 默认走哪一路：`<endpoint>/<model-id>`（`<endpoint>` 位可写端点 id 或路由名）
    pub model: String,
    /// 具名路由：`[routes.auto] = { endpoints = ["…"] }`
    pub routes: std::collections::BTreeMap<String, RouteConfig>,
    /// 压缩这一路用哪一路（缺省 = 会话模型）
    pub compaction: CompactionConfig,
    /// 默认模型（必须存在于某 provider 的 models 中）
    pub default_model: String,
    /// 最大输出 token（全局默认；provider 可用 max_tokens 覆盖）
    pub max_tokens: u32,
    /// 主 agent 名下的子 agent 池上限（待机 + 休眠都算）
    pub max_sub_agents: usize,
    /// 空闲多久释放内存（秒）：子 agent 空闲休眠与会话闲置卸载共用
    pub idle_timeout_secs: u64,
    pub reasoning_effort: Option<String>,
    pub thinking_enabled: Option<bool>,
    pub thinking_budget: Option<u32>,
    /// 全局 HTTP headers（provider 的 http_headers 同名字段优先）
    pub custom_headers: HashMap<String, String>,
    pub hooks: Vec<HookConfig>,
    /// 多端点配置（[agent].endpoints；空 = 装配报错）
    pub endpoints: Vec<EndpointInfo>,
    /// 走哪个供应商：`"auto"` = 在各家之间自动选（一家失败换下一家）；某个端点 id
    /// = 固定那一家；None = 由模型名找到声明它的端点
    pub provider: Option<String>,
    /// 主/子 Agent 的上下文额度；未设置时跟随模型窗口
    pub context_limits: ContextLimits,
    /// 上下文策略全局默认（AgentConfig.context_policy 可按 agent 覆盖）
    pub context_policy: ContextPolicy,
    /// harness 配置表：名字 → 一套具名的装配预设，spawn_agent 的 harness 参数按名读它
    pub harness: HarnessConfigTable,
}

// ─── 上下文额度 ───────────────────────────────────────────────

/// [agent] 段的两档上下文额度：主 agent 与子 agent 各一份。
///
/// None 或 0 表示采用当前模型声明的上下文窗口；配置值大于模型窗口时，
/// 实际仍按模型窗口执行。两类 Agent 分别计算自己的有效额度。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ContextLimits {
    pub main_max_tokens: Option<u32>,
    pub sub_agent_max_tokens: Option<u32>,
}

impl ContextLimits {
    /// 某个角色的额度上限：角色是装配方自己的事实（它知道在配谁），
    /// 选好档之后内核只收这一个数
    pub fn max_tokens_for(&self, kind: AgentKind) -> Option<u32> {
        match kind {
            AgentKind::Main => self.main_max_tokens,
            AgentKind::Sub => self.sub_agent_max_tokens,
        }
    }
}

impl Default for AgentSettings {
    fn default() -> Self {
        Self {
            model: String::new(),
            routes: std::collections::BTreeMap::new(),
            compaction: CompactionConfig::default(),
            default_model: String::new(),
            max_tokens: 16_384,
            max_sub_agents: 10,
            idle_timeout_secs: 300,
            reasoning_effort: None,
            thinking_enabled: None,
            thinking_budget: None,
            custom_headers: HashMap::new(),
            hooks: Vec::new(),
            endpoints: Vec::new(),
            provider: None,
            context_limits: ContextLimits::default(),
            context_policy: ContextPolicy::default(),
            harness: HarnessConfigTable::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ContextLimits;
    use crate::agent::AgentKind;

    /// 两档各管各的：按角色取，不看另一档
    #[test]
    fn each_role_takes_its_own_tier() {
        let limits = ContextLimits {
            main_max_tokens: Some(120_000),
            sub_agent_max_tokens: Some(60_000),
        };
        assert_eq!(limits.max_tokens_for(AgentKind::Main), Some(120_000));
        assert_eq!(limits.max_tokens_for(AgentKind::Sub), Some(60_000));
    }
}
