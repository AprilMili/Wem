//! 会话侧的工具面：主 agent 与子 agent 各自能看见哪些工具。这是产品的规则，
//! 内核只按交上来的名单吸附。

use std::sync::{Arc, RwLock};

use crate::agent::AgentKind;
use crate::agent::tools::{ToolRegistry, ToolSurface};

/// 子 agent 的工具面（正向清单）：干活要的本事，不含派发与管理。
///
/// 为什么是这些：读 / 写 / 改 / 搜 / 跑命令是执行任务的四肢；current_time 与
/// timer 是它自己控制节奏的手段（timer 替代反复读 task_output 的轮询）；
/// task_* 是它自己起的后台命令的出口；source_list / source_get 是自省（看有
/// 哪些能力、某个来源为什么不可用）；send_to_main 是交回结果的唯一通道——
/// 没有它，子 agent 跑完也交不回结果；source_set_enabled 让它在需要时打开
/// 可选来源（渐进披露）。
///
/// 为什么不含这些：spawn_agent / fork_current / release_agent /
/// stop_sub_agent / send_to_sub_agent / agent_list 是派发、打断与池管理，只属于
/// 主 agent（子 agent 不能再派活，否则任务树失去边界）；ask_user 是用户通道，
/// 只属于主 agent（子 agent 要问用户，就把问题带回主 agent）。
const SUB_AGENT_TOOLS: &[&str] = &[
    "read_file",
    "write_file",
    "apply_patch",
    "glob",
    "grep",
    "shell_exec",
    "current_time",
    "timer",
    "task_list",
    "task_output",
    "task_terminate",
    "source_list",
    "source_get",
    "source_set_enabled",
    "history_search",
    RETURN_CHANNEL,
];

/// 子 → 主的回传通道：子 agent 的白名单裁不掉它（裁掉就跑完也交不回结果）；
/// 主 agent 没有上级，所以反过来不给主 agent
///
/// 名字的措辞归 AssemblyPrompt::report_channel_name（模型看得见），这里只是工具
/// 注册用的数据——const 里不能调 trait 方法，两者的一致性由下面的用例钉住。
/// 成员的观察任务（subagents/observe.rs）按这个名字认「这一轮汇报过了」
pub(crate) const RETURN_CHANNEL: &str = "send_to_main";
const MAIN_AGENT_EXCLUDED_TOOLS: &[&str] = &[RETURN_CHANNEL];

/// 会话侧的工具面装配。
///
/// - 主 agent：注册表全量 − 回传通道；白名单不参与裁剪——配置里的白名单是
///   创建会话时物化的「当时的全部工具」快照，按它裁剪会让后加的工具
///（history_search / timer / source_list …）对老会话永远不可见
/// - 子 agent：正向清单 ∩ 注册表，再按白名单（spawn 的 tools 参数 narrow 后）
///   收窄；白名单里点名可选来源的 operation（MCP 工具按需授予）是清单之外
///   唯一的开口
pub(crate) struct SessionToolSurface {
    /// 已启用的可选来源 id（会话级；source_set_enabled 写它）。
    /// 来源开不开是产品配置，内核不认识这个概念——它只看到这份名单
    enabled_sources: Arc<RwLock<Vec<String>>>,
    /// 这份工具面属于谁：主 agent 拿注册表全量 − 回传通道，子 agent 拿正向清单
    kind: AgentKind,
}

impl SessionToolSurface {
    pub(crate) fn new(enabled_sources: Arc<RwLock<Vec<String>>>, kind: AgentKind) -> Self {
        Self {
            enabled_sources,
            kind,
        }
    }
}

impl ToolSurface for SessionToolSurface {
    /// 未知工具名的说明：最近邻建议交给纠错模块出词（内核只带事实与清单）
    fn explain_unknown(&self, name: &str, available: &[String]) -> Option<String> {
        let names: Vec<&str> = available.iter().map(String::as_str).collect();
        crate::agent::tools::suggestion::unknown_tool_suggestion(name, &names)
    }

    fn names(&self, allowed: &[String], registry: &ToolRegistry) -> Vec<String> {
        let all = registry.all_names();
        let enabled = self
            .enabled_sources
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let allowed_canonical = registry.canonicalize_names(allowed);
        // 候选资格：无来源（运行时注入）/ 核心来源 / 已启用来源 / 白名单点名。
        // 名单之外的一切都进不了声明面——预算只决定可选来源进不进
        let candidate = |name: &str| -> bool {
            match registry.get(name).and_then(|entry| entry.source) {
                None => true,
                Some(source) => {
                    crate::agent::tools::is_core_source(source.as_str())
                        || enabled.iter().any(|id| id == source.as_str())
                        || allowed_canonical.iter().any(|candidate| candidate == name)
                }
            }
        };
        let keep = |names: Vec<String>| -> Vec<String> {
            names.into_iter().filter(|name| candidate(name)).collect()
        };
        match self.kind {
            AgentKind::Main => keep(
                all.into_iter()
                    .filter(|name| !MAIN_AGENT_EXCLUDED_TOOLS.contains(&name.as_str()))
                    .collect(),
            ),
            AgentKind::Sub => {
                let base: Vec<String> = SUB_AGENT_TOOLS
                    .iter()
                    .filter(|name| all.iter().any(|registered| registered == *name))
                    .map(|name| (*name).to_string())
                    .collect();
                if allowed.is_empty() {
                    return keep(base);
                }
                let mut names: Vec<String> = base
                    .into_iter()
                    .filter(|name| allowed_canonical.iter().any(|candidate| candidate == name))
                    .collect();
                // 回传通道不受白名单裁剪（见 RETURN_CHANNEL）
                if all.iter().any(|registered| registered == RETURN_CHANNEL)
                    && !names.iter().any(|present| present == RETURN_CHANNEL)
                {
                    names.push(RETURN_CHANNEL.to_string());
                }
                for name in &allowed_canonical {
                    let Some(entry) = registry.get(name) else {
                        continue;
                    };
                    let Some(source) = entry.source.as_ref() else {
                        continue;
                    };
                    if !crate::agent::tools::is_core_source(source.as_str())
                        && !names.iter().any(|present| present == name)
                    {
                        names.push(name.clone());
                    }
                }
                keep(names)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::prompt::AssemblyPrompt as _;
    use crate::agent::tools::AgentToolSet;

    /// 回传通道名在工具注册（数据）与提示词（措辞）之间只许有一份拼写
    #[test]
    fn return_channel_matches_the_prompt_text_name() {
        assert_eq!(
            super::RETURN_CHANNEL,
            crate::agent::prompt::DefaultPrompt.report_channel_name(),
            "工具注册的名字与 AssemblyPrompt 给模型看的名字必须一致"
        );
    }

    /// 未知工具名经业务层出词：形近名给最近邻建议（内核只带名字与清单）
    #[test]
    fn unknown_tool_names_are_explained_by_the_business_surface() {
        let surface = SessionToolSurface::new(Default::default(), AgentKind::Main);
        let available = vec!["read_file".to_string(), "shell_exec".to_string()];
        let hint = surface
            .explain_unknown("read_fil", &available)
            .expect("形近名应给出建议");
        assert!(hint.contains("read_file"), "建议应点名最近邻：{hint}");
        assert!(
            surface.explain_unknown("zzz", &available).is_none(),
            "完全不像的名字不给建议（内核口径：只说工具不存在）"
        );
    }

    /// 可选来源默认只可发现、不声明；核心工具不受影响
    #[test]
    fn optional_sources_are_discoverable_but_not_declared_by_default() {
        let registry = crate::tests::probe_registry();
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");
        // 来源没启用 → 工具面不给它候选；内核只按名单吸附
        let names =
            SessionToolSurface::new(Default::default(), AgentKind::Main).names(&[], &registry);
        let set = AgentToolSet::resolve(
            &registry,
            &names,
            "",
            crate::agent::runtime::ContextPolicy::default().tool_schema_budget_tokens,
        );

        assert!(set.contains("read_file"));
        assert!(set.contains("source_list"));
        assert!(!set.contains("mcp__demo__probe"));
        assert!(set.discoverable_source_ids().contains("mcp:demo"));
    }
}
