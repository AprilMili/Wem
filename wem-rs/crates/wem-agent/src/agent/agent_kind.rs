//! agent 的角色。
//!
//! 出线的那一份在 wem-protocol 的 wire/agent/kind，由 daemon 投影。主 agent 的
//! 逻辑 id 是会话域的键约定，见 sessions::MAIN_AGENT_ID。
//!
//! 角色是会话域的事实（谁收用户输入、谁能派发、按哪一档取上下文额度、拿哪一份
//! 工具名单）；内核不认识它——装配时按角色算好的额度与两份工具名单进出生档案。

/// 一个会话恒有一个 Main：唯一收用户输入、能派发。
/// Sub 由 Main 派发，且不能再派。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentKind {
    Main,
    Sub,
}
