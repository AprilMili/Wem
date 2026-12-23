//! 出生名单的在册校验：独立使用的出生点与产品的出生检查（sessions::birth_check）都走它。
//! 产品子 agent 另加一层「拿得到」的判据，那是产品的角色规矩，在 sessions 的
//! birth_check 与 tool_allowlist。

use crate::agent::assembly::readiness::{Finding, Level};
use crate::agent::tools::ToolRegistry;

/// 两份名单里每个名字都得在册（先过别名表归一）。不在册的收进发现点名，附上可用的——
/// 读的人不必再查一次注册表。带着有空缺的名单出生等于能力静默缺失
pub fn check_registered(
    registry: &ToolRegistry,
    allowed: Option<&[String]>,
    denied: &[String],
    findings: &mut Vec<Finding>,
) {
    let mut unknown = Vec::new();
    if let Some(allowed) = allowed {
        registry.resolve_names(allowed, |name| unknown.push(name.to_string()));
    }
    registry.resolve_names(denied, |name| unknown.push(name.to_string()));
    if unknown.is_empty() {
        return;
    }
    findings.push(Finding {
        level: Level::Error,
        message: format!(
            "工具名单里有不在注册表里的名字：{}；可用的有：{}",
            unknown.join("、"),
            registry.all_names().join("、")
        ),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::assembly::readiness::birth_refusal;

    /// 在册与别名都过（允许、拒绝两份名单都查）；不在册的点名并附可用清单
    #[test]
    fn registered_and_aliased_names_pass_and_unknown_ones_are_named() {
        let registry = crate::tests::probe_registry();
        let mut findings = Vec::new();
        check_registered(&registry, Some(&["read".to_string()]), &[], &mut findings);
        check_registered(&registry, None, &["grep".to_string()], &mut findings);
        assert!(findings.is_empty(), "{findings:?}");

        check_registered(&registry, None, &["ghost".to_string()], &mut findings);
        let refusal = birth_refusal(&findings).expect("不在册的名字必须拒");
        assert!(
            refusal.contains("ghost") && refusal.contains("read_file"),
            "{refusal}"
        );
    }
}
