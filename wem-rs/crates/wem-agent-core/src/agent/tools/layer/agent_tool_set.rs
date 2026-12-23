//! AgentToolSet — 某个 Agent 在某个 Step 实际可用的工具快照。
//!
//! ToolRegistry 是进程级工具箱，会随来源变化；每个 Step 由循环按出生名单从工具箱
//! 解析一次，随组装请求交给上下文管理器——管理器不认识工具箱，模型声明和工具
//! 执行都使用这份快照。

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::Arc;

use crate::agent::tools::tool_source::is_core_source;
use crate::model::ToolDef;

use super::tool_registry::{ToolEntry, ToolRegistry};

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
    /// 解析时按它裁过可选来源（0 = 不限）。报告判声明总量越没越线读的也是这个数：
    /// 预算随算好的表走，不再随组装请求送第二遍
    schema_budget_tokens: u32,
}

impl AgentToolSet {
    /// 空表：从没组装过的账、只关心消息的上下文用它——没有声明、没有指南、
    /// 没有可发现的来源，预算不限
    pub fn empty() -> Self {
        Self {
            entries: BTreeMap::new(),
            defs: Vec::new().into(),
            generation: 0,
            discoverable_sources: BTreeSet::new(),
            deferred_sources: Vec::new(),
            aliases: BTreeMap::new(),
            schema_budget_tokens: 0,
        }
    }

    /// 这个工具的结果是否只由输入决定（可折叠重复结果）。工具没在快照里 = false
    pub fn repeat_safe(&self, name: &str) -> bool {
        self.entries
            .get(name)
            .is_some_and(|entry| entry.tool().repeat_safe())
    }

    /// 按出生名单与注册表此刻的状态解析一步的工具集。候选 = 允许名单（None 取全量）
    /// 别名归一后 ∩ 在册 ∧ 来源允许 − 拒绝名单（也先归一）。来源允许 = 无来源（运行时
    /// 注入）/ 核心来源 / 本作用域已启用的可选来源 / 被允许名单点名的可选来源：点名即
    /// 候选，所以派发方按需授予的 MCP 工具不必先开来源开关。可选来源仍按 schema 预算
    /// 决定进不进；撤回或换名的工具（归一后取不到条目）当它不在本步可用。
    /// scope 是内核给的不透明作用域键：来源开关按它分桶，别的会话开了不算这里开了
    pub fn resolve(
        registry: &ToolRegistry,
        allowed: Option<&[String]>,
        denied: &[String],
        scope: &str,
        agent_id: &str,
        schema_budget: u32,
    ) -> Self {
        // 名单可能存着改名前的旧写法（派发方写的、老会话带来的），按字面求交会被
        // 静默剔除；认不出来的名字留痕——静默剔掉会被读成「这个 agent 本来就没有
        // 这项能力」
        let canonical = |names: &[String]| {
            registry.resolve_names(names, |name| {
                tracing::warn!(tool = %name, agent = %agent_id, "工具名未注册，已剔除");
            })
        };
        let candidates = allowed
            .map(canonical)
            .unwrap_or_else(|| registry.all_names());
        let denied: BTreeSet<String> = canonical(denied).into_iter().collect();
        let mut selected: BTreeMap<String, ToolEntry> = BTreeMap::new();
        let mut optional_sources: BTreeMap<String, Vec<ToolEntry>> = BTreeMap::new();
        for name in candidates {
            if denied.contains(&name) {
                continue;
            }
            // 归一时还在册、取时已被换下（MCP 在线替换）：当它不在本步可用
            let Some(entry) = registry.get(&name) else {
                continue;
            };
            let Some(source) = entry.source.as_ref() else {
                selected.insert(name, entry);
                continue;
            };
            let source_key = source.as_str().to_string();
            if is_core_source(&source_key) {
                selected.insert(name, entry);
            } else if allowed.is_some() || registry.is_source_enabled(scope, &source_key) {
                optional_sources.entry(source_key).or_default().push(entry);
            }
        }
        // 可发现 = 注册表里出现过的来源，加上安装方交代过没装成的来源（它们没有
        // 工具条目）。按注册表全量算：目录查询要能问到「没进本步名单」的来源
        let discoverable_sources: BTreeSet<String> = registry
            .source_ids()
            .into_iter()
            .chain(registry.source_failures().into_keys())
            .map(|source| source.as_str().to_string())
            .collect();

        let mut used_tokens = selected
            .values()
            .map(|entry| entry.spec.estimate_tokens())
            .sum::<u32>();
        let mut deferred_sources = Vec::new();
        for (source, entries) in optional_sources {
            let source_tokens: u32 = entries
                .iter()
                .map(|entry| entry.spec.estimate_tokens())
                .sum();
            let fits = schema_budget == 0 || used_tokens + source_tokens <= schema_budget;
            if fits {
                used_tokens += source_tokens;
                selected.extend(
                    entries
                        .into_iter()
                        .map(|entry| (entry.spec.name.clone(), entry)),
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
            schema_budget_tokens: schema_budget,
        }
    }

    /// 模型写的工具名 → 本快照里的规范名。先认拼写差异，再查别名；目标不在本
    /// 快照里就不映射，走「未知工具」。命中别名时带一句说明，执行后回灌给模型
    pub(crate) fn resolve_name(&self, name: &str) -> Option<(String, Option<String>)> {
        let available: Vec<String> = self.entries.keys().cloned().collect();
        super::tool_args::resolve_tool_name(name, &available, &self.aliases)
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

    /// 解析这张表时用的工具声明预算（0 = 不限）
    pub fn schema_budget_tokens(&self) -> u32 {
        self.schema_budget_tokens
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::agent::tools::tool_source::ToolSource;
    use crate::agent::tools::{Tool, ToolContext, ToolResult};

    /// 用例里的作用域键（产品给会话 id；内核不解释）
    const SCOPE: &str = "session-a";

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

    fn names_of(set: &AgentToolSet) -> Vec<String> {
        set.defs().iter().map(|def| def.name.clone()).collect()
    }

    /// 空名单 = 空集，不是「全部」
    #[test]
    fn empty_names_resolve_to_an_empty_set() {
        let registry = crate::tests::probe_registry();
        let set = AgentToolSet::resolve(&registry, Some(&[]), &[], SCOPE, "", 0);
        assert!(set.defs().is_empty());
    }

    /// None = 全量：注册表里此刻有的都进（新注册的工具下一次解析自动出现）
    #[test]
    fn no_allowlist_takes_the_whole_registry() {
        let registry = crate::tests::probe_registry();
        let set = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 0);
        assert_eq!(names_of(&set), registry.all_names());
        registry.register_in(ToolSource::builtin("probe"), Arc::new(LiveProbe));
        let next = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 0);
        assert!(next.contains("live_probe"), "新注册的工具自动出现");
    }

    #[test]
    fn names_are_the_authority() {
        let registry = crate::tests::probe_registry();
        let set = AgentToolSet::resolve(
            &registry,
            Some(&s(&["read_file", "grep"])),
            &[],
            SCOPE,
            "",
            0,
        );
        assert_eq!(names_of(&set), vec!["grep", "read_file"]);
    }

    /// 注册表里没有的名字进不了本步的工具集（留痕在 registry 的 resolve_names 上）
    #[test]
    fn unknown_names_are_dropped_from_the_set() {
        let registry = crate::tests::probe_registry();
        let set = AgentToolSet::resolve(
            &registry,
            Some(&s(&["read_file", "nope"])),
            &[],
            SCOPE,
            "",
            0,
        );
        assert!(set.contains("read_file"));
        assert!(!set.contains("nope"));
    }

    /// 名单可能存着改名前的旧写法（会话配置持久化了当时的工具集快照），吸附前
    /// 必须先归一到注册表规范名。实测过：八个子 agent 里五个报告「没有
    /// read_file」，只因为 spawn 继承到的名单里写的是旧名。
    #[test]
    fn stale_names_are_canonicalized_before_matching() {
        let registry = crate::tests::probe_registry();
        let set = AgentToolSet::resolve(&registry, Some(&s(&["read"])), &[], SCOPE, "", 0);
        assert!(set.contains("read_file"), "别名要归一成规范名");
    }

    /// 拒绝名单在允许名单之后再减一层，别名写法同样生效（主 agent 用它排除回传通道）
    #[test]
    fn denied_names_are_removed_even_when_written_as_an_alias() {
        let registry = crate::tests::probe_registry();
        let all = registry.all_names();
        let set = AgentToolSet::resolve(
            &registry,
            Some(&all),
            &s(&["rg", "write_file"]),
            SCOPE,
            "",
            0,
        );
        assert!(set.contains("read_file"));
        assert!(!set.contains("grep"), "别名 rg 也要拒成 grep");
        assert!(!set.contains("write_file"));
        // None 取全量时拒绝名单照样生效
        let set = AgentToolSet::resolve(&registry, None, &s(&["read"]), SCOPE, "", 0);
        assert!(!set.contains("read_file"));
        assert!(set.contains("grep"));
    }

    /// 名单即候选：内核不额外放宽
    #[test]
    fn only_names_in_the_list_can_be_declared() {
        let registry = crate::tests::probe_registry();
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");
        let set = AgentToolSet::resolve(&registry, Some(&s(&["read_file"])), &[], SCOPE, "", 0);
        assert!(!set.contains("mcp__demo__probe"));

        let set = AgentToolSet::resolve(
            &registry,
            Some(&s(&["read_file", "mcp__demo__probe"])),
            &[],
            SCOPE,
            "",
            0,
        );
        assert!(set.contains("mcp__demo__probe"));
    }

    /// 可选来源默认只可发现、不声明：没启用也没被名单点名的，全量名单下也不进；
    /// 来源开关一开，下一次解析就进
    #[test]
    fn optional_sources_are_discoverable_but_not_declared_by_default() {
        let registry = crate::tests::probe_registry();
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");
        let set = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 0);
        assert!(set.contains("read_file"));
        assert!(!set.contains("mcp__demo__probe"));
        assert!(set.discoverable_source_ids().contains("mcp:demo"));

        registry.set_source_enabled(SCOPE, "mcp:demo", true);
        assert!(registry.is_source_enabled(SCOPE, "mcp:demo"));
        let set = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 0);
        assert!(set.contains("mcp__demo__probe"), "已启用的可选来源进声明面");

        registry.set_source_enabled(SCOPE, "mcp:demo", false);
        assert!(!registry.is_source_enabled(SCOPE, "mcp:demo"));
        let set = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 0);
        assert!(!set.contains("mcp__demo__probe"), "关掉就回到只可发现");
    }

    /// 来源开关按作用域记：A 会话开了不算 B 会话开了——没记过的作用域就是空
    #[test]
    fn a_source_enabled_in_one_scope_does_not_leak_into_another() {
        let registry = crate::tests::probe_registry();
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");
        registry.set_source_enabled("session-a", "mcp:demo", true);

        assert!(registry.is_source_enabled("session-a", "mcp:demo"));
        assert!(!registry.is_source_enabled("session-b", "mcp:demo"));
        let other = AgentToolSet::resolve(&registry, None, &[], "session-b", "", 0);
        assert!(
            !other.contains("mcp__demo__probe"),
            "别的会话拨的开关不能替这个会话打开"
        );
        // 名单点名不受作用域影响：点名即候选
        let named = AgentToolSet::resolve(
            &registry,
            Some(&s(&["read_file", "mcp__demo__probe"])),
            &[],
            "session-b",
            "",
            0,
        );
        assert!(named.contains("mcp__demo__probe"));
    }

    /// 来源开关是注册表的变化：代际递增、订阅者收到通知（会话据此推元数据）；
    /// 已是目标状态不算变化，关到最后一个来源时这一桶撤掉
    #[tokio::test]
    async fn toggling_a_source_bumps_the_generation_and_notifies_watchers() {
        let registry = ToolRegistry::new();
        let mut changes = registry.subscribe_changes();
        let before = registry.generation();
        registry.set_source_enabled(SCOPE, "mcp:demo", true);
        assert!(registry.generation() > before, "开关要算一次工具集合变化");
        assert!(changes.recv().await.is_ok(), "订阅者要收到通知");
        // 已经是目标状态：不算变化
        let settled = registry.generation();
        registry.set_source_enabled(SCOPE, "mcp:demo", true);
        assert_eq!(registry.generation(), settled, "没变就不发通知");
        // 没记过的作用域关东西：本来就关着，也不算变化
        registry.set_source_enabled("never-seen", "mcp:demo", false);
        assert_eq!(registry.generation(), settled, "空桶上的关不算变化");
    }

    #[test]
    fn optional_source_in_the_candidate_list_is_discoverable() {
        let registry = crate::tests::probe_registry();
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");
        let set = AgentToolSet::resolve(&registry, Some(&registry.all_names()), &[], SCOPE, "", 0);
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
        let set = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 0);
        assert_eq!(set.generation(), generation);
        assert!(set.contains("read_file"));

        registry.remove_origin(&crate::agent::tools::ToolOrigin::BuiltIn);
        assert!(!registry.all_names().iter().any(|name| name == "read_file"));
        assert!(set.contains("read_file"), "Step 快照不随工具箱变化");
    }

    /// 预算随表走：解析时按它裁过可选来源，报告判越线读的是同一个数；空表不限
    #[test]
    fn the_schema_budget_travels_with_the_resolved_set() {
        let registry = crate::tests::probe_registry();
        let set = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 1_024);
        assert_eq!(set.schema_budget_tokens(), 1_024);

        let empty = AgentToolSet::empty();
        assert!(empty.defs().is_empty());
        assert!(empty.discoverable_source_ids().is_empty());
        assert_eq!(empty.schema_budget_tokens(), 0);
    }

    #[test]
    fn next_resolution_sees_runtime_tool_changes() {
        let registry = ToolRegistry::new();
        let first = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 0);
        assert!(!first.contains("live_probe"));

        registry.register_in(ToolSource::builtin("probe"), Arc::new(LiveProbe));
        let next = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 0);
        assert!(next.contains("live_probe"));
    }

    #[test]
    fn optional_sources_are_deferred_when_schema_budget_is_exceeded() {
        let registry = crate::tests::probe_registry();
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");

        // 没启用也没被点名的可选来源连候选都不是：不进声明面，也不算推迟
        let set = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 0);
        assert!(!set.contains("mcp__demo__probe"));
        assert!(set.deferred_source_ids().is_empty(), "不是候选就不是推迟");

        // 启用后进候选，预算决定进不进：装不下就整组推迟
        registry.set_source_enabled(SCOPE, "mcp:demo", true);
        let set = AgentToolSet::resolve(&registry, None, &[], SCOPE, "", 1);

        assert!(set.contains("read_file"), "核心工具不受可选来源预算影响");
        assert!(!set.contains("mcp__demo__probe"));
        assert_eq!(set.deferred_source_ids(), &["mcp:demo".to_string()]);

        // 点名即可选来源进候选，预算照样决定进不进
        let set = AgentToolSet::resolve(
            &registry,
            Some(&s(&["read_file", "mcp__demo__probe"])),
            &[],
            SCOPE,
            "",
            1,
        );
        assert!(!set.contains("mcp__demo__probe"));
        assert_eq!(set.deferred_source_ids(), &["mcp:demo".to_string()]);
    }
}
