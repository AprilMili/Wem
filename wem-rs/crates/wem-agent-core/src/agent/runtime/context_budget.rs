//! 上下文额度：模型没声明窗口时的兜底，与每步有效额度的算法。
//!
//! 额度属于本次模型路由：每轮组装前按「模型声明 > 默认」解析，会话不保存固定预算。

/// 默认上下文预算（模型条目未声明 ctx 时的兜底）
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
