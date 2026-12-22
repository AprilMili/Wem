//! 生命周期钩子：在固定的三个时机起用户脚本，拿它的结论收紧这次动作。
//!
//! 协议：
//! - stdin 喂完整 payload：{"event", "session_id", "cwd", "tool", "tool_input", "tool_result"?}
//! - 退出码三级：0 = 放行；1 = 给用户看的错误（显示不阻断）；2 = 给模型的阻塞错误；
//!   其余退出码与没有退出码（被信号终止）不是结论，按执行失败处理
//! - stdout 以 { 开头时尝试 JSON 决策：
//!   {"decision": "block"|"approve"|"ask", "reason", "updatedInput"?, "additionalContext"?}
//!   - block → 同 exit 2（收窄）
//!   - ask → 强制询问（收窄：hook 只能收紧，approve 记录但忽略——不变量）
//!   - additionalContext → 作为附加内容回灌模型
//! - 单 hook 超时（默认 10s，按执行失败处理）——脚本挂死不拖死工具批次；
//!   失败/超时在把关事件上按拒绝、在旁听事件上按放行（判据见 event）

mod hook;
mod hook_decision;
mod hook_event;
mod runner;
mod shared;

pub use hook::Hook;
pub use hook_decision::{HookDecision, HookOutcome};
pub use hook_event::HookEvent;
pub use runner::HookEngine;
pub use shared::SharedHooks;
