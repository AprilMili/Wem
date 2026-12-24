//! 子 agent 的工具名单：出生时由产品从派发参数算出来的允许名单，与「子 agent 拿得到」
//! 的判据（出生检查 sessions::birth_check 查名单时用）。
//!
//! 主 agent 不要清单：允许名单 None（全量，跟着注册表走），拒绝名单只有回传通道。
//! 子 agent 拿不到派发与管理（spawn_agent / fork_current / release_agent / stop_sub_agent /
//! send_to_sub_agent / agent_list / agent_configure）和用户通道（ask_user），不是内核按
//! 角色猜的——它的出生名单里就没有这些。内核只做集合运算，不认识任何一个工具名

use crate::agent::tools::ToolRegistry;

/// 子 agent 的工具清单（正向）：干活要的本事，不含派发与管理。
///
/// 为什么是这些：读 / 写 / 改 / 搜 / 跑命令是执行任务的四肢；current_time 与
/// timer 是它自己控制节奏的手段（timer 替代反复读 task_output 的轮询）；
/// task_* 是它自己起的后台命令的出口；source_list / source_get 是自省（看有
/// 哪些能力、某个来源为什么不可用）；send_to_main 是主动给主 agent 发消息的
/// 通道；source_set_enabled 让它在需要时打开可选来源（渐进披露）。
///
/// 为什么不含这些：派发、打断、改设置与池管理只属于主 agent（子 agent 不能再派活，
/// 否则任务树失去边界；它用什么模型也由派发它的主 agent 定）；ask_user 是用户通道，
/// 只属于主 agent（子 agent 要问用户，就把问题带回主 agent）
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

/// 子 → 主的消息通道：子 agent 的允许名单收窄到只剩一个工具时也留着它（裁掉就没法
/// 主动发消息）；主 agent 没有上级，所以反过来拒绝它。
///
/// 名字的措辞归 PromptText::ReportChannelName（模型看得见），这里只是工具
/// 注册用的数据——const 里不能调 trait 方法，两者的一致性由下面的用例钉住
pub(crate) const RETURN_CHANNEL: &str = "send_to_main";

/// 子 agent 的出生允许名单：SUB_AGENT_TOOLS ∩ 注册表，再按派发方点名的工具收窄，
/// 并上回传通道；派发方点名的可选来源 operation（MCP 工具按需授予）保留——点名即
/// 候选，不必先开来源开关。拒绝名单为空。
///
/// 派发方点名的每个工具都必须落进名单：不在册、或不在子 agent 的清单里（派发与
/// 管理、用户通道），当场报错点名——静默剔掉等于让它带着有空缺的名单出生
pub(crate) fn sub_agent_tools(
    registry: &ToolRegistry,
    requested: Option<&[String]>,
) -> Result<Vec<String>, String> {
    let base: Vec<String> = SUB_AGENT_TOOLS
        .iter()
        .filter(|name| registry.get(name).is_some())
        .map(|name| (*name).to_string())
        .collect();
    let Some(requested) = requested.filter(|list| !list.is_empty()) else {
        return Ok(base);
    };
    let mut unknown = Vec::new();
    let requested = registry.resolve_names(requested, |name| unknown.push(name.to_string()));
    if !unknown.is_empty() {
        return Err(format!(
            "派发时点名的工具不在注册表里：{}；可用的有：{}",
            unknown.join("、"),
            registry.all_names().join("、")
        ));
    }
    let mut names: Vec<String> = base
        .iter()
        .filter(|name| requested.contains(name))
        .cloned()
        .collect();
    for name in &requested {
        if names.contains(name) {
            continue;
        }
        if sub_agent_can_have(registry, name) {
            names.push(name.clone());
        } else {
            return Err(format!(
                "子 agent 拿不到工具 {name}：派发、管理与用户通道只属于主 agent，不在子 agent 的工具清单里"
            ));
        }
    }
    if !names.iter().any(|name| name == RETURN_CHANNEL) && registry.get(RETURN_CHANNEL).is_some() {
        names.push(RETURN_CHANNEL.to_string());
    }
    Ok(names)
}

/// 子 agent 拿得到某个工具：在它的清单里，或来自可选来源（MCP 工具按需点名）
pub(crate) fn sub_agent_can_have(registry: &ToolRegistry, name: &str) -> bool {
    SUB_AGENT_TOOLS.contains(&name)
        || registry.get(name).is_some_and(|entry| {
            entry
                .source
                .as_ref()
                .is_some_and(|source| !crate::agent::tools::is_core_source(source.as_str()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::runtime::{Prompt as _, PromptText};

    fn names(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| (*item).to_string()).collect()
    }

    /// 消息通道名在工具注册（数据）与提示词（措辞）之间只许有一份拼写
    #[test]
    fn return_channel_matches_the_prompt_text_name() {
        assert_eq!(
            RETURN_CHANNEL,
            crate::agent::prompt::DefaultPrompt.text(PromptText::ReportChannelName),
            "工具注册的名字与文案给模型看的名字必须一致"
        );
    }

    /// 不收窄：清单 ∩ 注册表（装配后注册表里的都有），恒含回传通道，
    /// 永远没有派发、管理、改设置与用户通道
    #[test]
    fn the_default_sub_agent_list_is_the_catalog_minus_dispatch_and_user_channel() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let list = sub_agent_tools(&mgr.tool_registry(), None).expect("不收窄不会失败");
        for name in ["read_file", "send_to_main", "source_set_enabled"] {
            assert!(list.contains(&name.to_string()), "{name} 应在: {list:?}");
        }
        for name in [
            "spawn_agent",
            "ask_user",
            "fork_current",
            "release_agent",
            "stop_sub_agent",
            "send_to_sub_agent",
            "agent_list",
            "agent_configure",
        ] {
            assert!(
                mgr.tool_registry().get(name).is_some(),
                "{name} 应在注册表里（否则下面的「拿不到」断言没有意义）"
            );
            assert!(!list.contains(&name.to_string()), "{name} 不该在: {list:?}");
        }
    }

    /// 派发方点名收窄：只留交集，回传通道不受裁剪；点名的可选来源 operation 保留
    #[test]
    fn requested_tools_narrow_the_list_but_never_cut_the_return_channel() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        crate::tests::install_optional_source(&mgr.tool_registry(), "demo", "mcp__demo__probe");
        let list = sub_agent_tools(
            &mgr.tool_registry(),
            Some(&names(&["read_file", "file_write", "mcp__demo__probe"])),
        )
        .expect("点名的都在册");
        assert_eq!(
            list,
            names(&[
                "read_file",
                "write_file",
                "mcp__demo__probe",
                "send_to_main"
            ]),
            "旧名 file_write 归一成 write_file；点名的 MCP 工具保留；回传通道并回来（排在最后）"
        );
    }

    /// 两份名单写错名字出生报错：不在册的点名；在册但子 agent 拿不到的也点名
    #[test]
    fn unknown_or_unreachable_requested_tools_are_refused_by_name() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let error = sub_agent_tools(&mgr.tool_registry(), Some(&names(&["read_file", "nope"])))
            .expect_err("不在册的名字必须拒");
        assert!(error.contains("nope"), "{error}");
        assert!(error.contains("read_file"), "要列出可用的：{error}");

        let error = sub_agent_tools(&mgr.tool_registry(), Some(&names(&["spawn_agent"])))
            .expect_err("派发工具只属于主 agent");
        assert!(error.contains("spawn_agent"), "{error}");
        let error = sub_agent_tools(&mgr.tool_registry(), Some(&names(&["ask_user"])))
            .expect_err("用户通道只属于主 agent");
        assert!(error.contains("ask_user"), "{error}");
    }
}
