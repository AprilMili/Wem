//! 上下文额度：主 Agent 与子 Agent 各自可用的上限（None = 采用模型窗口）。

use serde::{Deserialize, Serialize};

/// 主 Agent 与子 Agent 可使用的上下文额度。
///
/// None 或 0 表示采用当前模型声明的上下文窗口；配置值大于模型窗口时，
/// 实际仍按模型窗口执行。两类 Agent 分别计算自己的有效额度。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextLimits {
    pub main_max_tokens: Option<u32>,
    pub sub_agent_max_tokens: Option<u32>,
}
