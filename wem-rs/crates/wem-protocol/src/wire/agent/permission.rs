//! 权限协议 — 客户端展示权限决策、传审批决定所需的数据模型

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// 规则行为 — allow / deny / ask
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum BehaviorView {
    Allow,
    Deny,
    Ask,
}

/// 规则值 — ToolName 或 ToolName(content)
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
pub struct RuleValueView {
    pub tool_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule_content: Option<String>,
}

impl RuleValueView {
    pub fn tool(name: impl Into<String>) -> Self {
        Self {
            tool_name: name.into(),
            rule_content: None,
        }
    }

    pub fn with_content(name: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            tool_name: name.into(),
            rule_content: Some(content.into()),
        }
    }
}

/// 规则来源 — 决定优先级与落盘位置。优先级：Session > Folder > Global。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RuleSourceView {
    Global,
    Folder,
    Session,
}

impl RuleSourceView {
    pub fn priority(self) -> u8 {
        match self {
            Self::Global => 0,
            Self::Folder => 1,
            Self::Session => 2,
        }
    }
}

/// 一条完整规则
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
pub struct PermissionRuleView {
    pub source: RuleSourceView,
    pub behavior: BehaviorView,
    pub value: RuleValueView,
}

/// 权限快照（/permissions 展示）：规则 + 免打扰开关一并返回。
/// bypass 是引擎级状态而非规则，放进同一份快照是为了让界面用一次请求
/// 就能回答「为什么没问我权限」——分两次取会让两个事实在显示上打架
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, TS)]
pub struct PermissionSnapshotView {
    /// 免打扰：跳过 ask 规则的询问，deny 与 Forbid 仍生效
    pub bypass: bool,
    /// 规则快照（deny 组在前，组内 Session > Folder > Global）
    pub rules: Vec<PermissionRuleView>,
}

/// 决策原因 — 供 UI 呈现「为什么问 / 为什么拒绝 / 为什么放行」，也用于审计与排查
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DecisionReasonView {
    Rule {
        rule: PermissionRuleView,
    },
    SafetyCheck {
        reason: String,
    },
    /// 钩子要求确认（与安全检查分开：界面与日志要能区分是谁在问）
    Hook {
        reason: String,
    },
    /// 权限配置读不出来或解析失败：引擎 fail-closed，拒绝全部调用
    ConfigError {
        detail: String,
    },
    /// 工具级硬阻断，任何规则豁免不了
    Forbid {
        reason: String,
    },
    /// 免打扰（bypass）开关放行——与「无规则命中」可区分，日志/界面
    /// 才能回答「为什么没问我权限」
    Bypass,
    /// 无规则命中时的链尾放行（缺省放行模型——规则表达一切，无模式开关）
    Default,
}

/// 用户在弹窗选"始终允许/始终拒绝"时产生
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuleUpdateView {
    AddRules {
        destination: RuleSourceView,
        rules: Vec<RuleValueView>,
        behavior: BehaviorView,
    },
    RemoveRules {
        destination: RuleSourceView,
        rules: Vec<RuleValueView>,
        behavior: BehaviorView,
    },
}

/// 用户在权限弹窗的选择（四态）
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum ApprovalDecisionView {
    AllowOnce,
    AllowAlways { rule: RuleValueView },
    Deny,
    DenyAlways { rule: RuleValueView },
}
