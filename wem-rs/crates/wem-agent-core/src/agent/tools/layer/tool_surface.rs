//! Agent 工具面——把进程级工具箱解析成某个 Agent 在当前 Step 可用的工具。
//!
//! 哪些工具给哪个 agent 是业务决定（主 / 子、harness 配置差异），由 ToolSurface
//! 的实现给出名单；这里只按名单吸附，内核不认识任何具体工具名。

use std::collections::HashSet;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use crate::agent::estimate::estimate_tool;
use crate::agent::tools::tool_source::ToolSource;
use crate::model::ToolDef;

use super::registry::{ToolEntry, ToolRegistry};

/// 某个 Agent 在某一步的工具名单（业务装配：哪些工具给谁）。
///
/// 每步都要重算，不能在装配时算一次就存下来：声明面要随运行时注册表变化
/// （MCP 来源在线安装/卸载、来源启用开关，都只在下一次 resolve 生效——见
/// next_resolution_sees_runtime_tool_changes）。允许名单（会话配置 / 派发方
/// 的 tools 参数）由实现决定怎么用：可以忽略，也可以在清单内再收窄。哪些工具
/// 给哪个 agent 是装配方的事实——它在 RuntimeDeps.surface 里交出这一份名单，
/// 内核不按角色猜
pub trait ToolSurface: Send + Sync {
    fn names(&self, allowed: &[String], registry: &ToolRegistry) -> Vec<String>;

    /// 未知工具名回给模型的说明（措辞归业务：最近邻建议、可用清单都行）。
    /// None = 内核只报「没有名为 X 的工具」——内核不认识具体工具名，不自己猜
    fn explain_unknown(&self, _name: &str, _available: &[String]) -> Option<String> {
        None
    }
}

/// 核心来源 = 内置来源：coding agent 的基础能力，直接进模型声明面，
/// 不需要 source_set_enabled。
///
/// 判据只有前缀一处。另存一份内置名单就是同一批名字的第三份拷贝：注册处改名
/// 而忘改名单，那个来源的工具会静默从模型声明面消失，要 source_set_enabled
/// 才回来。将来真有「内置但可选」的来源，那时再加一个显式标记，且只加在有
/// 需要的那一处。
pub fn is_core_source(source: &str) -> bool {
    source.starts_with(ToolSource::BUILTIN_PREFIX)
}

/// 全量工具面：名单 = 注册表全量，允许名单不收窄。没有产品偏好的调用方用它
#[derive(Debug, Clone, Copy, Default)]
pub struct AllTools;

impl ToolSurface for AllTools {
    fn names(&self, _allowed: &[String], registry: &ToolRegistry) -> Vec<String> {
        registry.all_names()
    }
}

/// 某个 Agent 在某个 Step 实际可用的工具快照。
///
/// ToolRegistry 是进程级工具箱，会随来源变化；AgentToolSet 在 Step
/// 组装开始时从工具箱解析一次，之后模型声明和工具执行都使用这份快照。
#[derive(Clone)]
pub struct AgentToolSet {
    /// 唯一真相：名字 → 条目（快照里实际可用的工具）
    entries: BTreeMap<String, ToolEntry>,
    /// 声明面的派生快照：resolve 时从 entries 生成一次，clone 时共享。
    /// 不另存一份「可独立更新」的列表——名字集合一律从 entries 取
    defs: Arc<[ToolDef]>,
    generation: u64,
    discoverable_sources: BTreeSet<String>,
    deferred_sources: Vec<String>,
    /// 注册表别名表的快照：模型写的名字按它归一到本快照里的规范名
    aliases: BTreeMap<String, String>,
}

impl AgentToolSet {
    /// 这个工具的结果是否只由输入决定（可折叠重复结果）。工具没在快照里 = false
    pub fn repeat_safe(&self, name: &str) -> bool {
        self.entries
            .get(name)
            .is_some_and(|entry| entry.tool().repeat_safe())
    }

    /// 名单即候选：调用方（业务 ToolSurface）已经决定「这个 agent 这一步能看到
    /// 哪些工具」，这里只做吸附——不存在的名字剔除并留痕（子 agent 名字写错会
    /// 静默变成「能力缺失」，不报就查不出来），可选来源按 schema 预算决定进不进
    pub fn resolve(
        registry: &ToolRegistry,
        names: &[String],
        agent_id: &str,
        schema_budget: u32,
    ) -> Self {
        let mut discoverable_sources = BTreeSet::new();
        let mut selected: BTreeMap<String, ToolEntry> = BTreeMap::new();
        let mut optional_sources: BTreeMap<String, Vec<ToolEntry>> = BTreeMap::new();
        // 名字按注册表别名归一到规范名：旧写法（file_read 之类）要能命中
        for name in registry.canonicalize_names(names) {
            let Some(entry) = registry.get(&name) else {
                tracing::warn!(tool = %name, agent = %agent_id, "工具名未注册，已剔除");
                continue;
            };
            let Some(source) = entry.source.as_ref() else {
                selected.insert(name.clone(), entry.clone());
                continue;
            };
            let source_key = source.as_str().to_string();
            discoverable_sources.insert(source_key.clone());
            // 核心来源直接进声明面；其余（可选来源）按 budget 决定，进不进的
            // 候选资格已由业务名单决定
            if is_core_source(&source_key) {
                selected.insert(name.clone(), entry.clone());
            } else {
                optional_sources.entry(source_key).or_default().push(entry);
            }
        }
        // 没装成的来源没有工具条目，但目录查询要能问到它为什么不可用：
        // 可发现 = 有工具条目，或安装方交代过它没装成
        // （按注册表全量算：目录查询要能问到「没进本步名单」的来源）
        for name in registry.all_names() {
            if let Some(entry) = registry.get(&name) {
                if let Some(source) = entry.source.as_ref() {
                    discoverable_sources.insert(source.as_str().to_string());
                }
            }
        }
        discoverable_sources.extend(
            registry
                .source_failures()
                .into_keys()
                .map(|source| source.as_str().to_string()),
        );

        let mut used_tokens = selected
            .values()
            .map(|entry| estimate_tool(&entry.spec.model_def()))
            .sum::<u32>();
        let mut deferred_sources = Vec::new();
        for (source, entries) in optional_sources {
            let source_tokens: u32 = entries
                .iter()
                .map(|entry| estimate_tool(&entry.spec.model_def()))
                .sum();
            let fits = schema_budget == 0 || used_tokens + source_tokens <= schema_budget;
            if fits {
                used_tokens += source_tokens;
                selected.extend(
                    entries
                        .into_iter()
                        .map(|entry| (entry.spec.name.clone(), entry.clone())),
                );
            } else {
                deferred_sources.push(source);
            }
        }
        let defs: Arc<[ToolDef]> = selected
            .values()
            .map(|entry| entry.spec.model_def())
            .collect();

        Self {
            entries: selected,
            defs,
            generation: registry.generation(),
            discoverable_sources,
            deferred_sources,
            aliases: registry.aliases(),
        }
    }

    /// 模型写的工具名 → 本快照里的规范名。先认拼写差异，再查别名；目标不在本
    /// 快照里就不映射，走「未知工具」。命中别名时带一句说明，执行后回灌给模型
    pub(crate) fn resolve_name(&self, name: &str) -> Option<(String, Option<String>)> {
        let available: Vec<String> = self.entries.keys().cloned().collect();
        super::args::resolve_tool_name(name, &available, &self.aliases)
    }

    pub(crate) fn get(&self, name: &str) -> Option<&ToolEntry> {
        self.entries.get(name)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    pub fn defs(&self) -> &[ToolDef] {
        &self.defs
    }

    pub fn prompts(&self) -> Vec<(&str, &str)> {
        self.entries
            .values()
            .map(|entry| (entry.spec.name.as_str(), entry.spec.usage.as_str()))
            .collect()
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn source_ids(&self) -> HashSet<String> {
        self.entries
            .values()
            .filter_map(|entry| entry.source.as_ref().map(|id| id.as_str().to_string()))
            .collect()
    }

    pub fn discoverable_source_ids(&self) -> HashSet<String> {
        self.discoverable_sources.iter().cloned().collect()
    }

    pub fn deferred_source_ids(&self) -> &[String] {
        &self.deferred_sources
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::agent::tools::{Tool, ToolContext, ToolResult};

    struct LiveProbe;

    #[async_trait::async_trait]
    impl Tool for LiveProbe {
        fn name(&self) -> &str {
            "live_probe"
        }

        fn description(&self) -> &str {
            "live probe"
        }

        fn input_schema(&self) -> serde_json::Value {
            serde_json::json!({})
        }

        fn summary(&self, _: &serde_json::Value, _: &ToolResult) -> String {
            "probe".into()
        }

        async fn execute(&self, _: serde_json::Value, _: &ToolContext) -> ToolResult {
            ToolResult::ok("ok")
        }
    }

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    /// 空名单 = 空集，不是「全部」
    #[test]
    fn empty_names_resolve_to_an_empty_set() {
        let registry = crate::tests::probe_registry();
        let set = AgentToolSet::resolve(&registry, &[], "", 0);
        assert!(set.defs().is_empty());
    }

    #[test]
    fn names_are_the_authority() {
        let registry = crate::tests::probe_registry();
        let set = AgentToolSet::resolve(&registry, &s(&["read_file", "grep"]), "", 0);
        let names: Vec<&str> = set.defs().iter().map(|def| def.name.as_str()).collect();
        assert_eq!(names, vec!["grep", "read_file"]);
    }

    /// 全量工具面交回注册表的全部名字，允许名单不收窄
    #[test]
    fn all_tools_names_the_whole_registry_regardless_of_the_allowlist() {
        let registry = crate::tests::probe_registry();
        let names = AllTools.names(&s(&["read_file"]), &registry);
        assert_eq!(names, registry.all_names());
        assert!(names.contains(&"grep".to_string()), "名单外的也在");
    }

    #[test]
    fn unknown_names_are_silently_dropped() {
        let registry = crate::tests::probe_registry();
        let set = AgentToolSet::resolve(&registry, &s(&["read_file", "nope"]), "", 0);
        assert!(set.contains("read_file"));
        assert!(!set.contains("nope"));
    }

    /// 名单可能存着改名前的旧写法（会话配置持久化了当时的工具集快照），吸附前
    /// 必须先归一到注册表规范名。实测过：八个子 agent 里五个报告「没有
    /// read_file」，只因为 spawn 继承到的名单里写的是旧名。
    #[test]
    fn stale_names_are_canonicalized_before_matching() {
        let registry = crate::tests::probe_registry();
        let set = AgentToolSet::resolve(&registry, &s(&["read"]), "", 0);
        assert!(set.contains("read_file"), "别名要归一成规范名");
    }

    /// 名单即候选：业务决定候选，内核不额外放宽
    #[test]
    fn only_names_in_the_list_can_be_declared() {
        let registry = crate::tests::probe_registry();
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");
        let set = AgentToolSet::resolve(&registry, &s(&["read_file"]), "", 0);
        assert!(!set.contains("mcp__demo__probe"));

        let set = AgentToolSet::resolve(&registry, &s(&["read_file", "mcp__demo__probe"]), "", 0);
        assert!(set.contains("mcp__demo__probe"));
    }

    #[test]
    fn optional_source_in_the_candidate_list_is_discoverable() {
        let registry = crate::tests::probe_registry();
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");
        let set = AgentToolSet::resolve(&registry, &registry.all_names(), "", 0);
        assert!(
            set.contains("mcp__demo__probe"),
            "候选名单里的可选来源进声明面"
        );
        assert!(set.discoverable_source_ids().contains("mcp:demo"));
    }

    #[test]
    fn agent_tool_set_is_a_snapshot() {
        let registry = crate::tests::probe_registry();
        let generation = registry.generation();
        let set = AgentToolSet::resolve(&registry, &registry.all_names(), "", 0);
        assert_eq!(set.generation(), generation);
        assert!(set.contains("read_file"));

        registry.remove_origin(&crate::agent::tools::ToolOrigin::BuiltIn);
        assert!(!registry.all_names().iter().any(|name| name == "read_file"));
        assert!(set.contains("read_file"), "Step 快照不随工具箱变化");
    }

    #[test]
    fn next_resolution_sees_runtime_tool_changes() {
        let registry = ToolRegistry::new();
        let first = AgentToolSet::resolve(&registry, &registry.all_names(), "", 0);
        assert!(!first.contains("live_probe"));

        registry.register_runtime(Arc::new(LiveProbe));
        let next = AgentToolSet::resolve(&registry, &registry.all_names(), "", 0);
        assert!(next.contains("live_probe"));
    }

    #[test]
    fn optional_sources_are_deferred_when_schema_budget_is_exceeded() {
        let registry = crate::tests::probe_registry();
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");
        let set = AgentToolSet::resolve(&registry, &registry.all_names(), "", 1);

        assert!(set.contains("read_file"), "核心工具不受可选来源预算影响");
        assert!(!set.contains("mcp__demo__probe"));
        assert_eq!(set.deferred_source_ids(), &["mcp:demo".to_string()]);
    }
}
