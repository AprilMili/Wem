//! agent 的角色。
//!
//! 出线的那一份在 wem-protocol 的 wire/agent/kind，由 daemon 投影。
//! 主 agent 的逻辑 id 是会话域的键约定，在 wem-agent 的 sessions::MAIN_AGENT_ID。
//! 内核只把角色当标签用：按角色取预算、交给工具面。

/// 一个会话恒有一个 Main：唯一收用户输入、能派发。
/// Sub 由 Main 派发，且不能再派。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKind {
    Main,
    Sub,
}
