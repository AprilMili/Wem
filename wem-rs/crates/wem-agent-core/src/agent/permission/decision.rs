//! 判决与回执 — 为什么这么判，以及用户怎么答。
//!
//! 三种词各说一件事：DecisionReason（这次为什么问 / 为什么拒绝 / 为什么放行）、
//! RuleUpdate（引擎随 Ask 给出的规则建议）、ApprovalDecision（弹窗四态的选择）。
//! 都出线：出线的那一份在 wem-protocol 的 wire/agent/permission，由 daemon 投影。

use super::rule::{Behavior, PermissionRule, RuleSource, RuleValue};

// ─── 放行凭据 ─────────────────────────────────────────────────

/// 通过权限门的凭据。
///
/// 它是工具执行上下文（ToolContext）的构造前提：拿不到凭据就构造不出上下文，
/// 也就跑不了任何工具。构造函数只在权限域（permission 及其子模块）里可见，
/// 也就是说凭据只能由权限引擎签发——判定放行（PermissionEngine::check）或
/// 用户点头（PermissionEngine::apply_approval）两处。
///
/// 这条路让「执行必须先过权限门」成为类型事实，而不是执行链上某个调用点的
/// 自觉。行为面由 runtime 的 tool_gate 测试钉住。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clearance(());

impl Clearance {
    /// 签发。可见性是这条不变量的执法者：权限域之外没有第二处能造出来
    pub(in crate::agent::permission) fn grant() -> Self {
        Self(())
    }

    /// 测试用凭据：用例直接驱动工具本体时用。只在依赖方的测试构建里存在
    ///（wem-agent 的 dev-dependency 打开 test-support）——正式构建里签发凭据
    /// 的路只有 grant 一条，不变量不靠自觉守
    #[cfg(feature = "test-support")]
    pub fn for_test() -> Self {
        Self(())
    }
}

/// 决策原因 — 供界面呈现「为什么问 / 为什么拒绝 / 为什么放行」，也用于审计与排查
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionReason {
    Rule {
        rule: PermissionRule,
    },
    /// 来源提示的 Confirm 要求确认（内置危险识别或工具自声明的破坏性）
    SafetyCheck {
        reason: String,
    },
    /// 进程式钩子要求确认（PreToolUse 的 ask）：与安全检查区分开——界面
    /// 显示的原因不同，排查时也要能看出是脚本在问而不是内置的危险识别
    Hook {
        reason: String,
    },
    /// 权限配置读不出来或解析失败：引擎 fail-closed，拒绝全部调用
    ConfigError {
        detail: String,
    },
    /// 工具级硬阻断（ToolVerdict::Forbid），任何规则豁免不了
    Forbid {
        reason: String,
    },
    /// 免打扰（bypass）开关放行——与「无规则命中」可区分，日志/界面
    /// 才能回答「为什么没问我权限」
    Bypass,
    /// 无规则命中时的链尾放行（缺省放行模型——规则表达一切，无模式开关）
    Default,
}

/// 引擎随 Ask 给出的规则建议：用户选「始终允许 / 始终拒绝」时落的就是这条值，
/// 客户端按按键决定方向（a 落 allow、d 落 deny）
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleUpdate {
    AddRules {
        destination: RuleSource,
        rules: Vec<RuleValue>,
        behavior: Behavior,
    },
    RemoveRules {
        destination: RuleSource,
        rules: Vec<RuleValue>,
        behavior: Behavior,
    },
}

/// 用户在弹窗的选择（四态）
#[derive(Debug, Clone)]
pub enum ApprovalDecision {
    AllowOnce,
    AllowAlways { rule: RuleValue },
    Deny,
    DenyAlways { rule: RuleValue },
}
