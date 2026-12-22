//! 上下文的会话级输入：策略、用户上下文、预算上限。
//!
//! 配置文件的形状在 wem-protocol 的 settings/context（前端照它渲染表单），
//! daemon 在装配时把它转成这一份。

use serde::{Deserialize, Serialize};

/// 带 serde 是因为随 AgentConfig 落库（agents 表的 config 列）；配置文件的形状
/// 在 wem-protocol，不直接反序列化成这一份
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextPolicy {
    /// 压缩线：用量达到预算的这个比例就压缩——先机械压缩（瞬时），
    /// 仍超线再在后台起摘要，执行不停，下一个 step 边界接上
    pub compact_threshold: f32,

    /// 压缩保留尾部消息数（保证当前任务上下文完整）
    pub compact_keep_tail: usize,
    /// 压不动上限：连续 N 次压缩后用量仍超压缩线 → 警告并停止自动压缩
    pub compact_max_retries: usize,

    /// 环境层开关（子 agent 精简策略：关闭后不注入环境快照与更新）
    pub include_environment: bool,
    /// Tool schema 的软预算。核心工具不受它影响；可选来源超限时延迟暴露。
    ///
    /// 防的是可选来源（MCP）的工具声明无上界地进每一步请求：声明按
    /// estimate_tools 估 token，与上下文占用同一把尺子，多占的就从对话窗口里扣。
    /// 数字依据：内置 15 个工具整套声明实测估 2_741 token，16_384 是给它之外
    /// 留出约五倍于内置量的可选来源空间；没有这个界，挂几十个工具的 server
    /// 每步都要付它的声明。超出的来源整组推迟（仍能在来源清单里看到，腾出
    /// 预算后下一步进声明面）；0 = 不限
    #[serde(rename = "tool_schema_budget")]
    pub tool_schema_budget_tokens: u32,
}

impl Default for ContextPolicy {
    fn default() -> Self {
        Self {
            compact_threshold: 0.85,

            compact_keep_tail: 4,
            compact_max_retries: 2,

            include_environment: true,
            tool_schema_budget_tokens: 16_384,
        }
    }
}

/// 客户端传递的用户当前状态，注入到 system prompt（环境层的来源）。
/// fork 时随上下文一起交给新 agent（内存里直接传，不序列化）
#[derive(Debug, Clone, Default)]
pub struct UserContext {
    /// IDE 集成上下文（客户端采集的原始终端/编辑器状态文本，进环境层）
    pub ide_context: Option<String>,
}

/// 默认上下文预算（模型条目未声明 ctx 时的兜底）。预算属于本次模型路由：
/// 每轮组装前按「模型声明 > 此默认」解析，会话不保存固定预算
pub const DEFAULT_MAX_CONTEXT_TOKENS: u32 = 200_000;

/// 计算一个 Agent 当前 Step 可以使用的上下文额度。
///
/// 模型窗口是硬上限，装配方给的额度只能在上限内收紧。None 或 0 表示不额外
/// 限制；配置错误不应制造一个无法工作的零窗口。
pub fn effective_context_budget_tokens(
    model_window: Option<u32>,
    configured_max: Option<u32>,
) -> u32 {
    let model_window = model_window.unwrap_or(DEFAULT_MAX_CONTEXT_TOKENS);
    configured_max
        .filter(|value| *value > 0)
        .map_or(model_window, |value| value.min(model_window))
}

#[cfg(test)]
mod tests {
    use super::effective_context_budget_tokens;

    #[test]
    fn a_configured_cap_only_tightens_the_model_window() {
        assert_eq!(
            effective_context_budget_tokens(Some(120_000), Some(80_000)),
            80_000
        );
        assert_eq!(
            effective_context_budget_tokens(Some(120_000), Some(140_000)),
            120_000
        );
    }

    #[test]
    fn unset_or_zero_caps_follow_the_model_window() {
        for configured_max in [None, Some(0)] {
            assert_eq!(
                effective_context_budget_tokens(Some(64_000), configured_max),
                64_000
            );
        }
    }

    #[test]
    fn missing_model_window_uses_the_protocol_default() {
        assert_eq!(
            effective_context_budget_tokens(None, None),
            super::DEFAULT_MAX_CONTEXT_TOKENS
        );
    }
}
