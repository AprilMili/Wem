//! Hook 判定 — 一条 hook 跑完算什么，以及没跑成算什么
//!
//! 只能收紧是这里的不变量：approve 记录但忽略，ask 转成一次真实询问。
//! 失败（起不来、超时、协议外退出码）按事件分档，判据不是宽容与否，而是
//! 「缺了这个结论会怎样」：PreToolUse 的结论就是这次调用能不能跑，缺了就无从
//! 证明，只能拒绝；PostToolUse / Stop 只是补充信息

use std::io;

#[derive(Debug, Clone)]
pub struct HookOutcome {
    /// 判定：放行 / 阻止（带原因）/ 强制询问（收窄）
    pub decision: HookDecision,
    /// hook 的 stdout（非空时携带，多个 hook 的输出拼接）。
    /// PostToolUse 把它作为附加内容回灌模型——「改完自动检查」的通道
    pub output: Option<String>,
    /// JSON 决策的 additionalContext（附加进模型上下文）
    pub additional_context: Option<String>,
}

impl HookOutcome {
    pub fn pass() -> Self {
        Self {
            decision: HookDecision::Pass,
            output: None,
            additional_context: None,
        }
    }
}

#[derive(Debug, Clone)]
pub enum HookDecision {
    /// 放行
    Pass,
    /// 阻止（带原因，回灌模型/用户）
    Block(String),
    /// 强制询问（hook 只能收紧——把这次调用交给权限引擎的审批通道，
    /// 与引擎自己判出的 Ask 同一条路：取消/超时/无通道一律按拒绝）
    Ask(String),
}

/// 把关事件上 hook 执行失败（起不来、超时、协议外退出码）的判定：拒绝。
/// 旁听事件不走这里——缺的只是附加信息，调用方留痕后继续跑下一条
///（见 HookEngine::run）
pub(crate) fn failure_outcome(reason: String) -> HookOutcome {
    HookOutcome {
        decision: HookDecision::Block(format!("hook 执行失败：{reason}")),
        output: None,
        additional_context: None,
    }
}

/// 退出码是否给出了协议内的结论。协议只定义三级（0 放行 / 1 非阻断错误 /
/// 2 阻断）；其余退出码与没有退出码（被信号终止）说明脚本没给出结论——按执行
/// 失败返回，放行还是拒绝由事件的把关性决定，不在这里当 0 处理
pub(crate) fn protocol_exit_code(code: Option<i32>) -> io::Result<i32> {
    match code {
        Some(code @ (0 | 1 | 2)) => Ok(code),
        Some(other) => Err(io::Error::new(
            io::ErrorKind::Other,
            format!("退出码 {other} 不在协议内（0 放行 / 1 非阻断错误 / 2 阻断）"),
        )),
        None => Err(io::Error::new(
            io::ErrorKind::Other,
            "没有退出码（被信号终止），脚本没给出结论",
        )),
    }
}

/// 退出码三级 + stdout JSON 决策的纯解析（shell 无关，便于单测直喂字符串）。
/// code 已经过 protocol_exit_code 把关
pub(crate) fn classify_output(stdout: &str, code: i32) -> HookOutcome {
    match code {
        2 => HookOutcome {
            decision: HookDecision::Block(if stdout.is_empty() {
                "blocked by hook".into()
            } else {
                stdout.to_string()
            }),
            output: None,
            additional_context: None,
        },
        1 => {
            // 给用户看的错误：显示（日志）但不阻断
            tracing::warn!(detail = %stdout, "hook 报告错误（非阻断）");
            HookOutcome::pass()
        }
        _ => {
            // 0：stdout 以 { 开头尝试 JSON 决策
            let mut outcome = HookOutcome {
                decision: HookDecision::Pass,
                output: (!stdout.is_empty() && !stdout.starts_with('{'))
                    .then(|| stdout.to_string()),
                additional_context: None,
            };
            if stdout.starts_with('{')
                && let Ok(v) = serde_json::from_str::<serde_json::Value>(stdout)
            {
                let reason = v
                    .get("reason")
                    .and_then(|r| r.as_str())
                    .unwrap_or("hook 决定")
                    .to_string();
                match v.get("decision").and_then(|d| d.as_str()) {
                    Some("block") => {
                        outcome.decision = HookDecision::Block(reason);
                    }
                    Some("ask") => {
                        outcome.decision = HookDecision::Ask(reason);
                    }
                    Some("approve") => {
                        // hook 只能收紧：approve 记录但忽略（不变量）
                        tracing::warn!("hook 请求 approve——忽略（自检只能收紧）");
                    }
                    _ => {}
                }
                if let Some(ctx) = v.get("additionalContext").and_then(|c| c.as_str())
                    && !ctx.is_empty()
                {
                    outcome.additional_context = Some(ctx.to_string());
                }
            }
            outcome
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_protocol_levels() {
        // exit 2 → Block（stdout 为原因）
        let out = classify_output("boom", 2);
        match out.decision {
            HookDecision::Block(r) => assert_eq!(r, "boom"),
            other => panic!("应 Block: {other:?}"),
        }
        // exit 1 → 放行（显示不阻断）
        assert!(matches!(
            classify_output("warn", 1).decision,
            HookDecision::Pass
        ));

        // exit 0 + stdout JSON decision=block
        let out = classify_output(r#"{"decision":"block","reason":"no"}"#, 0);
        match out.decision {
            HookDecision::Block(r) => assert_eq!(r, "no"),
            other => panic!("应 Block: {other:?}"),
        }

        // decision=ask（收窄：转强制询问）
        let out = classify_output(r#"{"decision":"ask","reason":"check"}"#, 0);
        assert!(matches!(out.decision, HookDecision::Ask(_)));

        // decision=approve 忽略（自检只能收紧）
        let out = classify_output(r#"{"decision":"approve"}"#, 0);
        assert!(matches!(out.decision, HookDecision::Pass));

        // additionalContext 解析
        let out = classify_output(r#"{"additionalContext":"ctx-here"}"#, 0);
        assert_eq!(out.additional_context.as_deref(), Some("ctx-here"));

        // 普通 stdout（非 JSON）→ output 携带（回灌通道）
        let out = classify_output("plain-text", 0);
        assert_eq!(out.output.as_deref(), Some("plain-text"));
    }

    /// 协议只定义三级退出码。127（脚本找不到，检查根本没跑）与被信号终止
    ///（没有退出码）都不是结论，不能当 0 处理
    #[test]
    fn exit_codes_outside_the_protocol_are_not_a_verdict() {
        assert_eq!(protocol_exit_code(Some(0)).ok(), Some(0));
        assert_eq!(protocol_exit_code(Some(1)).ok(), Some(1));
        assert_eq!(protocol_exit_code(Some(2)).ok(), Some(2));

        let Err(error) = protocol_exit_code(Some(127)) else {
            panic!("127 不该算结论");
        };
        assert!(error.to_string().contains("127"), "{error}");

        let Err(error) = protocol_exit_code(None) else {
            panic!("没有退出码不该算结论");
        };
        assert!(error.to_string().contains("信号"), "{error}");
    }
}
