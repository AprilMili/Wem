//! 工具执行前的权限拦截与决策。
//!
//! 核心认知：bypass 开关只免打扰（跳过 ask 规则 / 危险路径 / 危险命令），
//! 不解除约束——deny 规则与工具级 Forbid 仍然生效。详见 engine 的 check 方法文档。
//!
//! 出线的那一份（同样的名字）在 wem-protocol 的 wire/agent/permission，由 daemon
//! 投影；内核这套记事实，出线那套给界面。

pub mod config;
pub mod danger;
pub mod decision;
pub mod engine;
pub mod rule;
pub mod safety;
pub mod verdict;

pub use config::{
    LoadedRule, PermissionConfig, PermissionConfigError, folder_config_path, global_config_path,
    home_dir,
};
pub use decision::{ApprovalDecision, Clearance, DecisionReason, RuleUpdate};
pub use engine::PermissionSnapshot;
pub use engine::{Decision, PermissionEngine, ToolFacts};
pub use rule::{Behavior, PermissionRule, RuleSource, RuleValue};
pub use verdict::ToolVerdict;
