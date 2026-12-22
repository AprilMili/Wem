//! 权限的投影：规则、快照、决策原因与规则变更建议。
//!
//! 这些都是内核权限引擎的事实，协议原样搬出线：谁允许、依据哪条规则，界面上要能看。

use wem_protocol::wire::agent::permission::{
    BehaviorView, DecisionReasonView, PermissionRuleView, PermissionSnapshotView, RuleSourceView,
    RuleUpdateView, RuleValueView,
};

/// 权限快照：免打扰开关 + 规则列表，逐条翻
pub(crate) fn permission_snapshot_view(
    snapshot: &wem_agent::agent::permission::PermissionSnapshot,
) -> PermissionSnapshotView {
    let wem_agent::agent::permission::PermissionSnapshot { bypass, rules } = snapshot;
    PermissionSnapshotView {
        bypass: *bypass,
        rules: rules.iter().map(permission_rule_view).collect(),
    }
}

fn permission_rule_view(rule: &wem_agent::agent::permission::PermissionRule) -> PermissionRuleView {
    let wem_agent::agent::permission::PermissionRule {
        source,
        behavior,
        value,
    } = rule;
    PermissionRuleView {
        source: rule_source_view(*source),
        behavior: behavior_view(*behavior),
        value: rule_value_view(value),
    }
}

fn rule_value_view(value: &wem_agent::agent::permission::RuleValue) -> RuleValueView {
    let wem_agent::agent::permission::RuleValue {
        tool_name,
        rule_content,
    } = value;
    RuleValueView {
        tool_name: tool_name.clone(),
        rule_content: rule_content.clone(),
    }
}

fn rule_source_view(source: wem_agent::agent::permission::RuleSource) -> RuleSourceView {
    match source {
        wem_agent::agent::permission::RuleSource::Global => RuleSourceView::Global,
        wem_agent::agent::permission::RuleSource::Folder => RuleSourceView::Folder,
        wem_agent::agent::permission::RuleSource::Session => RuleSourceView::Session,
    }
}

fn behavior_view(behavior: wem_agent::agent::permission::Behavior) -> BehaviorView {
    match behavior {
        wem_agent::agent::permission::Behavior::Allow => BehaviorView::Allow,
        wem_agent::agent::permission::Behavior::Deny => BehaviorView::Deny,
        wem_agent::agent::permission::Behavior::Ask => BehaviorView::Ask,
    }
}

/// 决策原因逐档一一对应
pub(crate) fn decision_reason_view(
    reason: &wem_agent::agent::permission::DecisionReason,
) -> DecisionReasonView {
    match reason {
        wem_agent::agent::permission::DecisionReason::Rule { rule } => DecisionReasonView::Rule {
            rule: permission_rule_view(rule),
        },
        wem_agent::agent::permission::DecisionReason::SafetyCheck { reason } => {
            DecisionReasonView::SafetyCheck {
                reason: reason.clone(),
            }
        }
        wem_agent::agent::permission::DecisionReason::Hook { reason } => DecisionReasonView::Hook {
            reason: reason.clone(),
        },
        wem_agent::agent::permission::DecisionReason::ConfigError { detail } => {
            DecisionReasonView::ConfigError {
                detail: detail.clone(),
            }
        }
        wem_agent::agent::permission::DecisionReason::Forbid { reason } => {
            DecisionReasonView::Forbid {
                reason: reason.clone(),
            }
        }
        wem_agent::agent::permission::DecisionReason::Bypass => DecisionReasonView::Bypass,
        wem_agent::agent::permission::DecisionReason::Default => DecisionReasonView::Default,
    }
}

/// 规则变更两档一一对应
pub(crate) fn rule_update_view(
    update: &wem_agent::agent::permission::RuleUpdate,
) -> RuleUpdateView {
    match update {
        wem_agent::agent::permission::RuleUpdate::AddRules {
            destination,
            rules,
            behavior,
        } => RuleUpdateView::AddRules {
            destination: rule_source_view(*destination),
            rules: rules.iter().map(rule_value_view).collect(),
            behavior: behavior_view(*behavior),
        },
        wem_agent::agent::permission::RuleUpdate::RemoveRules {
            destination,
            rules,
            behavior,
        } => RuleUpdateView::RemoveRules {
            destination: rule_source_view(*destination),
            rules: rules.iter().map(rule_value_view).collect(),
            behavior: behavior_view(*behavior),
        },
    }
}
