//! AgentConfig — 一个 agent 的能力面：模型、采样、工具白名单、工作目录、上下文策略。
//!
//! 会话行里存的就是它（agents 表的 config 列），也是 AgentView.config 的内核那一份。
//! 出线的那一份在 wem-protocol 的 wire/agent/config，由 daemon 投影；两条形状各自
//! 独立，一边改字段另一边编译不过。

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use wem_agent_core::agent::runtime::ContextPolicy;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentConfig {
    pub model: String,
    pub temperature: f32,
    /// 工具白名单：运行时配置，不落盘。
    ///
    /// 一旦持久化，会话就会携带创建当时的工具集快照，工具改名后旧名在集合
    /// 求交时被静默剔除，子 agent 继承到残缺名单（实测：八个子 agent 里五个
    /// 拿不到 read_file，被迫绕过读前守卫）。子 agent 的收窄改由 spawn 参数
    /// 在运行时给出；会话行里的旧值反序列化时直接忽略，工具面永远按当前
    /// 注册表算
    #[serde(skip)]
    pub allowed_tools: Vec<String>,
    #[serde(default)]
    pub system_prompt_override: Option<String>,
    pub working_dir: PathBuf,
    /// 上下文策略（None = 用全局默认）
    #[serde(default)]
    pub context_policy: Option<ContextPolicy>,
    /// 全局助手会话（桌面端 ✦ 入口）：folder 归 NULL、working_dir 落
    /// ~/.wem/workspace。随 agent_joined 事件持久化，resume 自动恢复。
    #[serde(default)]
    pub is_global: bool,
    /// 会话级思考档位（三级配置最细一级：会话 > provider > 全局）。
    /// "off"/"low"/"medium"/"high"；None = 沿用 provider 端点的默认值
    #[serde(default)]
    pub thinking: Option<String>,

    /// 单次 Run 的 input+output 累计硬上限；上下文窗口额度由全局角色配置控制
    #[serde(default)]
    pub budget_tokens: Option<u64>,
    /// 压缩策略名（来自 harness 配置；None = core 的默认阈值策略）。
    /// 存在 agent 自己身上而不是每次现查 harness 表：休眠唤醒后策略不悄悄换一份
    #[serde(default)]
    pub compaction_strategy: Option<String>,
    /// 已启用的可选来源 id。核心来源不需要列出；空列表表示仅使用核心能力
    #[serde(default)]
    pub enabled_sources: Vec<String>,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            model: String::new(),
            temperature: 0.3,
            allowed_tools: vec![],
            system_prompt_override: None,
            working_dir: std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
            context_policy: None,
            is_global: false,
            thinking: None,

            budget_tokens: None,
            compaction_strategy: None,
            enabled_sources: Vec::new(),
        }
    }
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
    pub fn max_tokens_for(&self, kind: super::AgentKind) -> Option<u32> {
        match kind {
            super::AgentKind::Main => self.main_max_tokens,
            super::AgentKind::Sub => self.sub_agent_max_tokens,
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
