//! 生命周期钩子的业务侧：配置形状与内核机制形状的翻译。
//!
//! 配置文件的形状在 wem-protocol 的 settings/hooks，daemon 翻成这里的
//! HookConfig；进内核前经 From<HookConfig> for Hook 翻成机制形状——
//! matcher 怎么算「命中」（glob 整名锚定）是本产品对配置的解释，内核只调
//! 判定，不认识 glob。

mod hook_config;

pub use hook_config::HookConfig;
pub use wem_agent_core::agent::hook::{HookDecision, HookEngine, HookEvent, HookOutcome};
