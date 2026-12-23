//! PermissionEngine — 权限引擎实现
//!
//! 判定链（check 方法，顺序是不变量）：
//! 配置错误全拒 → 工具 Forbid → deny 规则 → 免打扰放行 → Session allow 豁免 →
//! ask 规则 → 来源提示的 Confirm → 缺省放行。
//! 前三步是拒绝段，命中即返回；之后的放行只有两种来由——豁免（免打扰、Session
//! allow）与链尾缺省。豁免只在第 4 步判一次：后面的两个询问点不再各自找豁免。

use std::path::{Path, PathBuf};

use super::decision::{ApprovalDecision, Clearance, DecisionReason, RuleUpdate};
use super::rule::{Behavior, PermissionRule, RuleSource, RuleValue, command_matches, path_matches};
use super::verdict::ToolVerdict;

/// 权限配置无法读取或解析。引擎保留错误并 fail-closed，不能把损坏文件
/// 当成“没有规则”；否则 deny/ask 会静默消失。加载与解析在业务侧
///（permissions.json 的形状与文件位置是业务的事），这里只收事实。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionConfigError {
    pub path: PathBuf,
    pub message: String,
}

impl std::fmt::Display for PermissionConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

impl std::error::Error for PermissionConfigError {}

/// 权限快照（/permissions 展示）：规则 + 免打扰开关一并返回。
/// bypass 是引擎级状态而非规则，放进同一份快照是为了让界面用一次请求
/// 就能回答「为什么没问我权限」——分两次取会让两个事实在显示上打架
#[derive(Debug, Clone)]
pub struct PermissionSnapshot {
    /// 免打扰：跳过 ask 规则的询问，deny 与 Forbid 仍生效
    pub bypass: bool,
    /// 规则快照（deny 组在前，组内 Session > Folder > Global）
    pub rules: Vec<PermissionRule>,
}

// ─── 决策输出 ─────────────────────────────────────────────────

/// 引擎 check() 的返回值：这次调用放不放行、为什么。出线的是它携带的
/// DecisionReason 与 RuleUpdate（随 PermissionRequired 事件与审批快照走），
/// 决策本身只在进程内传递
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow {
        reason: DecisionReason,
        /// 放行凭据：执行上下文（ToolContext）的构造前提，只有本引擎能签发
        clearance: Clearance,
    },
    Ask {
        message: String,
        reason: DecisionReason,
        suggestions: Vec<RuleUpdate>,
    },
    Deny {
        message: String,
        reason: DecisionReason,
    },
}

impl Decision {
    pub fn behavior(&self) -> Behavior {
        match self {
            Self::Allow { .. } => Behavior::Allow,
            Self::Ask { .. } => Behavior::Ask,
            Self::Deny { .. } => Behavior::Deny,
        }
    }
}

/// 检查引擎的输入事实。执行器负责提取，权限引擎负责解释和裁决。
pub struct ToolFacts<'a> {
    pub name: &'a str,
    /// 要碰的路径（FsTool::path_targets，已按会话工作目录解析为绝对路径）
    pub paths: &'a [PathBuf],
    /// 要跑的命令（ShellTool::command_target）
    pub command: Option<&'a str>,
    /// 外部来源给出的风险提示；只能收紧，不能放宽规则。Confirm 的豁免键是
    /// 本次调用的第三个可匹配值——MCP 这类既无命令也无路径的工具，规则靠它落
    pub provider_verdict: Option<ToolVerdict>,
}

// ─── 匹配 ─────────────────────────────────────────────────────

/// 规则匹配器：一次调用的全部可匹配值，规则集拿它判断一条规则命中没有。
///
/// 带内容的规则命中任一可匹配值即命中（收紧方向取并集）：命令按命令语义
///（前缀 / 精确）、路径按 glob、来源提示的豁免键按字面相等。豁免键是「以后都
/// 允许」落规则时的值，既无命令也无路径的调用只能靠它豁免
struct RuleMatcher<'a> {
    tool_name: &'a str,
    paths: &'a [PathBuf],
    command: Option<&'a str>,
    allow_key: Option<&'a str>,
    working_dir: &'a Path,
}

impl<'a> RuleMatcher<'a> {
    fn new(call: &'a ToolFacts<'a>, working_dir: &'a Path) -> Self {
        Self {
            tool_name: call.name,
            paths: call.paths,
            command: call.command,
            allow_key: match &call.provider_verdict {
                Some(ToolVerdict::Confirm { allow_key, .. }) => Some(allow_key.as_str()),
                _ => None,
            },
            working_dir,
        }
    }

    /// 只看一条路径：多路径调用逐路径判覆盖用，其余事实照带
    fn for_path(&self, path: &'a PathBuf) -> Self {
        Self {
            tool_name: self.tool_name,
            paths: std::slice::from_ref(path),
            command: self.command,
            allow_key: self.allow_key,
            working_dir: self.working_dir,
        }
    }

    fn matches(&self, rule: &PermissionRule) -> bool {
        if rule.value.tool_name != self.tool_name {
            return false;
        }
        let Some(content) = &rule.value.rule_content else {
            return true; // tool-wide 匹配所有
        };
        self.command
            .is_some_and(|command| command_matches(content, command))
            || self
                .paths
                .iter()
                .any(|path| path_matches(content, path, self.working_dir))
            || self
                .allow_key
                .is_some_and(|allow_key| allow_key == content.as_str())
    }

    /// 本次调用对应某条规则的具体值（「以后都允许」建议的载体）。
    fn suggested_value(&self, rule: &PermissionRule) -> RuleValue {
        if let Some(cmd) = self.command {
            RuleValue::with_content(self.tool_name, cmd)
        } else if let Some(content) = &rule.value.rule_content {
            self.paths
                .iter()
                .find(|path| path_matches(content, path, self.working_dir))
                .map(|path| RuleValue::with_content(self.tool_name, path.to_string_lossy()))
                .unwrap_or_else(|| rule.value.clone())
        } else {
            RuleValue::tool(self.tool_name)
        }
    }
}

/// 规则集 — deny / ask / allow 三组。allow 组是豁免档（「以后都允许」落的规则）：
/// 豁免 ask 规则与来源提示的 Confirm，不豁免 deny 与工具 Forbid。
/// 组内按 source 优先级降序（Session 在前）。
#[derive(Debug, Default, Clone)]
pub struct RuleSet {
    deny: Vec<PermissionRule>,
    ask: Vec<PermissionRule>,
    allow: Vec<PermissionRule>,
}

impl RuleSet {
    /// 从已加载规则构造（按 source 优先级排序）
    pub fn from_rules(rules: Vec<PermissionRule>) -> Self {
        let mut set = Self::default();
        for rule in rules {
            match rule.behavior {
                Behavior::Deny => set.deny.push(rule),
                Behavior::Ask => set.ask.push(rule),
                Behavior::Allow => set.allow.push(rule),
            }
        }
        // 各组按优先级降序（Session > Folder > Global）
        for g in [&mut set.deny, &mut set.ask, &mut set.allow] {
            g.sort_by_key(|r| std::cmp::Reverse(r.source.priority()));
        }
        set
    }

    fn group(&self, behavior: Behavior) -> &Vec<PermissionRule> {
        match behavior {
            Behavior::Deny => &self.deny,
            Behavior::Ask => &self.ask,
            Behavior::Allow => &self.allow,
        }
    }

    fn group_mut(&mut self, behavior: Behavior) -> &mut Vec<PermissionRule> {
        match behavior {
            Behavior::Deny => &mut self.deny,
            Behavior::Ask => &mut self.ask,
            Behavior::Allow => &mut self.allow,
        }
    }

    /// 找匹配的最高优先级规则（组内已排序，第一个匹配即最高优先级）
    fn find_match(&self, m: &RuleMatcher<'_>, behavior: Behavior) -> Option<&PermissionRule> {
        self.group(behavior).iter().find(|r| m.matches(r))
    }

    /// Session allow 的豁免判定——allow 豁免的唯一判据，ask 规则与来源提示的
    /// Confirm 都只认这里。带路径的调用要每条路径都被某条 Session allow 覆盖：
    /// 一部分放行、另一部分该问，整体只能问；无路径调用就是一次普通匹配。
    /// 多条路径由不同规则覆盖时，返回第一条路径命中的那条
    fn find_covering_session_allow(&self, call: &RuleMatcher<'_>) -> Option<&PermissionRule> {
        if call.paths.is_empty() {
            return self.find_session_allow(call);
        }
        let mut covering = None;
        for path in call.paths {
            let rule = self.find_session_allow(&call.for_path(path))?;
            covering.get_or_insert(rule);
        }
        covering
    }

    fn find_session_allow(&self, m: &RuleMatcher<'_>) -> Option<&PermissionRule> {
        self.group(Behavior::Allow)
            .iter()
            .find(|rule| rule.source == RuleSource::Session && m.matches(rule))
    }

    /// 追加会话规则（审批沉淀，最高优先级，插组首；去重）
    pub fn add_runtime(&mut self, value: RuleValue, behavior: Behavior) {
        let group = self.group_mut(behavior);
        group.retain(|r| r.value != value);
        group.insert(
            0,
            PermissionRule {
                source: RuleSource::Session,
                behavior,
                value,
            },
        );
    }

    /// 全部规则快照（deny、ask、allow 组依次；组内 source 优先级降序）。
    /// /permissions 命令经 RPC 透传给前端展示。
    pub fn list(&self) -> Vec<PermissionRule> {
        self.deny
            .iter()
            .chain(self.ask.iter())
            .chain(self.allow.iter())
            .cloned()
            .collect()
    }
}

// ─── PermissionEngine ──────────────────────────────────────────

/// 权限引擎 — 持有规则集与免打扰开关。模型是「缺省放行」：没命中任何
/// 收紧项就放行；收紧项 = deny 规则 / ask 规则 / 来源提示的 Confirm。
/// 免打扰开关跳过其中 ask 规则的询问（deny 与工具级 Forbid 不受影响）；
/// 配置加载失败时拒绝一切
#[derive(Debug, Clone)]
pub struct PermissionEngine {
    rules: RuleSet,
    /// 路径规则和工具事实共享的规范工作空间。工具给出的是按此目录解析后的
    /// 绝对路径；相对规则必须在这里先转成同一工作空间再匹配。
    working_dir: PathBuf,
    /// 加载失败的配置。非空时引擎 fail-closed，拒绝所有工具调用。
    config_errors: Vec<PermissionConfigError>,
    /// 免打扰：true 时跳过 ask 规则的询问，deny 与 Forbid 仍生效。
    /// Global/Folder 配置任一处为 true 即生效
    bypass: bool,
}

impl PermissionEngine {
    /// 用显式规则集构造，只给测试。
    #[cfg(test)]
    pub fn with_rules(rules: RuleSet, bypass: bool) -> Self {
        Self::from_parts(rules, Path::new("."), Vec::new(), bypass)
    }

    /// 全字段直构点：加载（业务侧）把规则、工作目录、加载失败事实与免打扰
    /// 开关备齐后从这里进引擎
    pub fn from_parts(
        rules: RuleSet,
        working_dir: &Path,
        config_errors: Vec<PermissionConfigError>,
        bypass: bool,
    ) -> Self {
        Self {
            rules,
            working_dir: working_dir.to_path_buf(),
            config_errors,
            bypass,
        }
    }

    /// 权限快照（/permissions 展示用）：规则（deny 组在前）+ 免打扰开关
    pub fn snapshot(&self) -> PermissionSnapshot {
        PermissionSnapshot {
            bypass: self.bypass,
            rules: self.rules.list(),
        }
    }

    /// 当前规则集（热重载时另一份引擎的规则从这里取）
    pub fn rules(&self) -> &RuleSet {
        &self.rules
    }

    /// 原地换掉配置来的规则（配置热重载）：审批沉淀下来的 Session 规则与免打扰
    /// 开关不动。判定每次调用都做，换完下一次判定就按新规则；正在等用户点头的
    /// 审批由调用方按新规则重判（会话层），引擎自己不认识挂起的交互
    pub fn replace_rules(&mut self, rules: RuleSet) {
        let mut merged = rules.list();
        merged.extend(
            self.rules
                .list()
                .into_iter()
                .filter(|rule| rule.source == RuleSource::Session),
        );
        self.rules = RuleSet::from_rules(merged);
    }

    /// 权限配置读取/解析错误。调用方应展示给用户；非空时 check 会拒绝。
    pub fn config_errors(&self) -> &[PermissionConfigError] {
        &self.config_errors
    }

    /// 核心决策入口。链序见模块注释
    pub fn check(&self, call: &ToolFacts<'_>) -> Decision {
        let matcher = RuleMatcher::new(call, &self.working_dir);
        let verdict = call.provider_verdict.as_ref();

        // 0. 配置损坏时无法证明 deny/ask 名单完整，拒绝全部工具调用。
        // 错误留在引擎里供 /permissions 或启动日志展示，不静默降级为空规则
        if !self.config_errors.is_empty() {
            let detail = self
                .config_errors
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ");
            return Decision::Deny {
                message: format!("权限配置加载失败，已拒绝全部工具调用：{detail}"),
                reason: DecisionReason::ConfigError { detail },
            };
        }

        // 1. 工具 Forbid：硬阻断，任何规则豁免不了
        if let Some(ToolVerdict::Forbid { reason }) = verdict {
            return Decision::Deny {
                message: reason.clone(),
                reason: DecisionReason::Forbid {
                    reason: reason.clone(),
                },
            };
        }

        // 2. deny 规则 → Deny
        if let Some(rule) = self.rules.find_match(&matcher, Behavior::Deny) {
            return Decision::Deny {
                message: format!("{} 被 deny 规则拒绝", call.name),
                reason: DecisionReason::Rule { rule: rule.clone() },
            };
        }

        // 3. 免打扰（bypass）：跳过下面所有询问。deny 与 Forbid 在上面已经生效——
        // bypass 解决「被打扰」，不是「无约束」；放行原因单列 Bypass，日志里能
        // 与「没命中规则」区分
        if self.bypass {
            return Decision::Allow {
                reason: DecisionReason::Bypass,
                clearance: Clearance::grant(),
            };
        }

        // 4. Session allow 豁免——allow 豁免的唯一判据，ask 规则与来源提示的
        // Confirm 都只认这里。只认 Session 层：allow 规则唯一的来源是审批沉淀，
        // 配置文件的形状里没有 allow（缺省放行模型下没有「常驻 allow」的意义）
        if let Some(rule) = self.rules.find_covering_session_allow(&matcher) {
            return Decision::Allow {
                reason: DecisionReason::Rule { rule: rule.clone() },
                clearance: Clearance::grant(),
            };
        }

        // 5. ask 规则 → Ask（带「以后都允许」建议——审批浮层的 a 键由此可用）
        if let Some(rule) = self.rules.find_match(&matcher, Behavior::Ask) {
            return Decision::Ask {
                message: format!("{} 匹配 ask 规则，需确认", call.name),
                reason: DecisionReason::Rule { rule: rule.clone() },
                suggestions: vec![RuleUpdate::AddRules {
                    destination: RuleSource::Session,
                    rules: vec![matcher.suggested_value(rule)],
                    behavior: Behavior::Allow,
                }],
            };
        }

        // 6. 来源提示的 Confirm → 没被第 4 步豁免就问；建议落的就是豁免键
        if let Some(ToolVerdict::Confirm { reason, allow_key }) = verdict {
            return Decision::Ask {
                message: format!("⚠ 该操作需确认：{reason}"),
                reason: DecisionReason::SafetyCheck {
                    reason: reason.clone(),
                },
                suggestions: vec![RuleUpdate::AddRules {
                    destination: RuleSource::Session,
                    rules: vec![RuleValue::with_content(call.name, allow_key)],
                    behavior: Behavior::Allow,
                }],
            };
        }

        // 7. 未命中任何拦截 → 放行（缺省放行：规则表达一切，无模式开关）
        Decision::Allow {
            reason: DecisionReason::Default,
            clearance: Clearance::grant(),
        }
    }

    /// 应用用户审批决定（弹窗选择）。
    /// DenyAlways 落 Session deny；AllowAlways 落 Session allow（豁免 ask 规则与
    /// 同键的 Confirm）。
    ///
    /// 返回值是放行凭据：用户点头就是一次放行，凭据同样由本引擎签发（见
    /// Clearance）。拒绝的两种档里只有允许的两档给出凭据。
    pub fn apply_approval(&mut self, dec: &ApprovalDecision) -> Option<Clearance> {
        match dec {
            ApprovalDecision::DenyAlways { rule } => {
                self.rules.add_runtime(rule.clone(), Behavior::Deny);
                None
            }
            ApprovalDecision::AllowAlways { rule } => {
                self.rules.add_runtime(rule.clone(), Behavior::Allow);
                Some(Clearance::grant())
            }
            ApprovalDecision::AllowOnce => Some(Clearance::grant()),
            ApprovalDecision::Deny => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_rules_order_deny_ask_allow() {
        // list 输出：deny、ask、allow 组依次；组内 Session > Folder > Global
        let mut set = RuleSet::from_rules(vec![
            PermissionRule {
                source: RuleSource::Global,
                behavior: Behavior::Ask,
                value: RuleValue::tool("shell_exec"),
            },
            PermissionRule {
                source: RuleSource::Folder,
                behavior: Behavior::Deny,
                value: RuleValue::tool("write_file"),
            },
        ]);
        set.add_runtime(
            RuleValue::with_content("shell_exec", "rm -rf:*"),
            Behavior::Deny,
        );
        set.add_runtime(
            RuleValue::with_content("shell_exec", "git push:*"),
            Behavior::Allow,
        );
        let engine = PermissionEngine::with_rules(set, false);

        let rules = engine.snapshot().rules;
        assert_eq!(rules.len(), 4);
        assert_eq!(rules[0].value.tool_name, "shell_exec"); // Session deny 最前
        assert_eq!(rules[0].source, RuleSource::Session);
        assert_eq!(rules[1].value.tool_name, "write_file"); // Folder deny
        assert_eq!(rules[2].behavior, Behavior::Ask); // ask 组在后
        assert_eq!(rules[3].behavior, Behavior::Allow); // allow 组最后
    }

    fn call_read(paths: &[PathBuf]) -> ToolFacts<'_> {
        ToolFacts {
            name: "read_file",
            paths,
            command: None,
            provider_verdict: None,
        }
    }

    fn call_bash(cmd: &str, provider_verdict: Option<ToolVerdict>) -> ToolFacts<'_> {
        ToolFacts {
            name: "shell_exec",
            paths: &[],
            command: Some(cmd),
            provider_verdict,
        }
    }

    /// MCP 工具的调用事实：既无命令也无路径，只有来源提示的豁免键
    fn call_mcp<'a>(name: &'a str, allow_key: &'a str) -> ToolFacts<'a> {
        ToolFacts {
            name,
            paths: &[],
            command: None,
            provider_verdict: confirm(allow_key),
        }
    }

    fn confirm(key: &str) -> Option<ToolVerdict> {
        Some(ToolVerdict::Confirm {
            reason: "来源提示要确认".into(),
            allow_key: key.into(),
        })
    }

    fn session_rule(behavior: Behavior, value: RuleValue) -> PermissionRule {
        PermissionRule {
            source: RuleSource::Session,
            behavior,
            value,
        }
    }

    fn always(value: RuleValue) -> Vec<RuleUpdate> {
        vec![RuleUpdate::AddRules {
            destination: RuleSource::Session,
            rules: vec![value],
            behavior: Behavior::Allow,
        }]
    }

    #[test]
    fn deny_overrides_everything() {
        let mut rules = RuleSet::default();
        rules.add_runtime(
            RuleValue::with_content("shell_exec", "rm -rf:*"),
            Behavior::Deny,
        );
        let engine = PermissionEngine::with_rules(rules, false);
        // rm -rf 被 deny（且优先于 Confirm 询问）
        assert!(matches!(
            engine.check(&call_bash("rm -rf /tmp/x", confirm("rm -rf:*"))),
            Decision::Deny { .. }
        ));
        // 非 rm 命令放行
        assert!(matches!(
            engine.check(&call_bash("ls", None)),
            Decision::Allow { .. }
        ));
    }

    #[test]
    fn forbid_cannot_be_allowed() {
        let mut rules = RuleSet::default();
        // 即使落了 tool-wide allow 规则，Forbid 仍拒绝（硬阻断），原因记 Forbid
        rules.add_runtime(RuleValue::tool("shell_exec"), Behavior::Allow);
        let engine = PermissionEngine::with_rules(rules, false);
        let v = Some(ToolVerdict::Forbid {
            reason: "禁止".into(),
        });
        assert_eq!(
            engine.check(&call_bash("anything", v)),
            Decision::Deny {
                message: "禁止".into(),
                reason: DecisionReason::Forbid {
                    reason: "禁止".into()
                },
            }
        );
    }

    #[test]
    fn config_error_fails_closed_and_is_exposed() {
        let error = PermissionConfigError {
            path: PathBuf::from(".wem/permissions.json"),
            message: "解析失败".into(),
        };
        let engine = PermissionEngine::from_parts(
            RuleSet::default(),
            Path::new("."),
            vec![error.clone()],
            false,
        );
        assert_eq!(engine.config_errors(), std::slice::from_ref(&error));
        assert_eq!(
            engine.check(&call_bash("cargo build", None)),
            Decision::Deny {
                message: format!("权限配置加载失败，已拒绝全部工具调用：{error}"),
                reason: DecisionReason::ConfigError {
                    detail: error.to_string()
                },
            }
        );
    }

    #[test]
    fn bypass_skips_all_asks_but_keeps_deny() {
        // ask 规则与来源提示的 Confirm 都该被 bypass 跳过；
        // 显式 deny 与工具 Forbid 仍然生效（bypass 只管不打扰）
        let mut rules = RuleSet::default();
        rules.add_runtime(RuleValue::tool("shell_exec"), Behavior::Ask);
        rules.add_runtime(
            RuleValue::with_content("shell_exec", "rm -rf:*"),
            Behavior::Deny,
        );
        let engine = PermissionEngine::from_parts(rules, Path::new("."), Vec::new(), true);

        // ask 规则命中 → 放行（非 bypass 下会是 Ask）
        assert!(matches!(
            engine.check(&call_bash("cargo build", None)),
            Decision::Allow { .. }
        ));
        // 来源提示的 Confirm → 放行
        assert!(matches!(
            engine.check(&call_bash("git push origin main", confirm("git push:*"))),
            Decision::Allow { .. }
        ));
        // deny 仍然拒绝
        assert!(matches!(
            engine.check(&call_bash("rm -rf /tmp/x", None)),
            Decision::Deny { .. }
        ));
        // 工具 Forbid 仍然拒绝
        let forbid = Some(ToolVerdict::Forbid {
            reason: "禁止".into(),
        });
        assert!(matches!(
            engine.check(&call_bash("anything", forbid)),
            Decision::Deny { .. }
        ));
    }

    #[test]
    fn multi_path_rules_require_all_paths_for_allow() {
        let p1 = PathBuf::from("src/one.rs");
        let p2 = PathBuf::from("src/two.rs");
        let paths = vec![p1.clone(), p2.clone()];

        let mut rules = RuleSet::default();
        rules.add_runtime(
            RuleValue::with_content("read_file", p2.to_string_lossy()),
            Behavior::Deny,
        );
        let engine = PermissionEngine::with_rules(rules, false);
        assert!(matches!(
            engine.check(&call_read(&paths)),
            Decision::Deny { .. }
        ));

        let mut rules = RuleSet::default();
        rules.add_runtime(
            RuleValue::with_content("read_file", p1.to_string_lossy()),
            Behavior::Allow,
        );
        rules.add_runtime(
            RuleValue::with_content("read_file", p2.to_string_lossy()),
            Behavior::Ask,
        );
        let engine = PermissionEngine::with_rules(rules, false);
        assert!(matches!(
            engine.check(&call_read(&paths)),
            Decision::Ask { .. }
        ));

        let mut rules = RuleSet::default();
        for path in [&p1, &p2] {
            rules.add_runtime(
                RuleValue::with_content("read_file", path.to_string_lossy()),
                Behavior::Allow,
            );
        }
        let engine = PermissionEngine::with_rules(rules, false);
        assert!(matches!(
            engine.check(&call_read(&paths)),
            Decision::Allow { .. }
        ));
    }

    /// MCP 破坏性工具：「以后都允许」落下的是豁免键规则，下次凭它放行（原因记
    /// Rule）；豁免按键不按 server——另一个工具的键照问
    #[test]
    fn mcp_destructive_tool_asks_once_then_allow_always_exempts_by_allow_key() {
        let key = "mcp__gh__delete_issue:*";
        let rule = RuleValue::with_content("mcp__gh__delete_issue", key);
        let mut engine = PermissionEngine::with_rules(RuleSet::default(), false);

        // 1. 问一次：原因是 SafetyCheck，建议落的正是豁免键
        assert_eq!(
            engine.check(&call_mcp("mcp__gh__delete_issue", key)),
            Decision::Ask {
                message: "⚠ 该操作需确认：来源提示要确认".into(),
                reason: DecisionReason::SafetyCheck {
                    reason: "来源提示要确认".into()
                },
                suggestions: always(rule.clone()),
            }
        );

        // 2. 用户「以后都允许」→ 同键的下一次调用放行，原因记那条 Session allow
        engine.apply_approval(&ApprovalDecision::AllowAlways { rule: rule.clone() });
        assert_eq!(
            engine.check(&call_mcp("mcp__gh__delete_issue", key)),
            Decision::Allow {
                reason: DecisionReason::Rule {
                    rule: session_rule(Behavior::Allow, rule)
                },
                clearance: Clearance::grant(),
            }
        );

        // 3. 另一个破坏性工具的键不吃这份豁免
        assert!(matches!(
            engine.check(&call_mcp("mcp__gh__delete_repo", "mcp__gh__delete_repo:*")),
            Decision::Ask { .. }
        ));
    }

    #[test]
    fn deny_always_on_an_mcp_tool_lands_a_rule_that_rejects_the_next_call() {
        let key = "mcp__gh__delete_repo:*";
        let mut engine = PermissionEngine::with_rules(RuleSet::default(), false);
        engine.apply_approval(&ApprovalDecision::DenyAlways {
            rule: RuleValue::with_content("mcp__gh__delete_repo", key),
        });
        assert_eq!(
            engine.check(&call_mcp("mcp__gh__delete_repo", key)),
            Decision::Deny {
                message: "mcp__gh__delete_repo 被 deny 规则拒绝".into(),
                reason: DecisionReason::Rule {
                    rule: session_rule(
                        Behavior::Deny,
                        RuleValue::with_content("mcp__gh__delete_repo", key)
                    )
                },
            }
        );
    }

    /// 带路径的 Confirm：豁免只在 Session allow 覆盖全部路径时成立——只放行
    /// 其中一条，另一条没人点头，整体还是问
    #[test]
    fn confirm_on_a_multi_path_call_is_exempted_only_when_every_path_is_allowed() {
        let p1 = PathBuf::from("src/one.rs");
        let p2 = PathBuf::from("src/two.rs");
        let paths = vec![p1.clone(), p2.clone()];
        let call = ToolFacts {
            name: "write_file",
            paths: &paths,
            command: None,
            provider_verdict: confirm("write_file:bulk:*"),
        };

        let mut rules = RuleSet::default();
        rules.add_runtime(
            RuleValue::with_content("write_file", p1.to_string_lossy()),
            Behavior::Allow,
        );
        let engine = PermissionEngine::with_rules(rules, false);
        assert!(matches!(engine.check(&call), Decision::Ask { .. }));

        let mut rules = RuleSet::default();
        for path in [&p1, &p2] {
            rules.add_runtime(
                RuleValue::with_content("write_file", path.to_string_lossy()),
                Behavior::Allow,
            );
        }
        let engine = PermissionEngine::with_rules(rules, false);
        assert_eq!(
            engine.check(&call),
            Decision::Allow {
                reason: DecisionReason::Rule {
                    rule: session_rule(
                        Behavior::Allow,
                        RuleValue::with_content("write_file", p1.to_string_lossy())
                    )
                },
                clearance: Clearance::grant(),
            }
        );
    }

    #[test]
    fn confirm_asks_then_allow_rule_exempts() {
        let mut engine = PermissionEngine::with_rules(RuleSet::default(), false);
        // 1. 无规则时 Confirm → Ask，且带落规则的 suggestion
        let d = engine.check(&call_bash("rm -rf build", confirm("rm -rf:*")));
        let Decision::Ask { suggestions, .. } = d else {
            panic!("Confirm 应询问, got: {d:?}");
        };
        assert_eq!(suggestions.len(), 1);

        // 2. 用户「以后都允许」落 allow 规则 → 同键 Confirm 不再问，原因记 Rule
        let rule = RuleValue::with_content("shell_exec", "rm -rf:*");
        engine.apply_approval(&ApprovalDecision::AllowAlways { rule: rule.clone() });
        assert_eq!(
            engine.check(&call_bash("rm -rf build", confirm("rm -rf:*"))),
            Decision::Allow {
                reason: DecisionReason::Rule {
                    rule: session_rule(Behavior::Allow, rule)
                },
                clearance: Clearance::grant(),
            }
        );
        // 3. 但不同键的 Confirm 仍问（豁免按豁免键，不按工具）
        assert!(matches!(
            engine.check(&call_bash("git push -f", confirm("git push --force:*"))),
            Decision::Ask { .. }
        ));
        // 4. allow 豁免不碰 deny（红线在链首）
        engine.apply_approval(&ApprovalDecision::DenyAlways {
            rule: RuleValue::with_content("shell_exec", "rm -rf:*"),
        });
        assert!(matches!(
            engine.check(&call_bash("rm -rf build", confirm("rm -rf:*"))),
            Decision::Deny { .. }
        ));
    }

    /// 定序：Session allow 压在 ask 规则之前——用户「以后都允许」一次，本作用域内
    /// 同类调用不再弹窗；建议精确到本次调用的目标（命令整条 / 命中路径）
    #[test]
    fn session_allow_exempts_ask_rules() {
        // ask 规则（文件夹层）命中且带建议
        let mut rules = RuleSet::from_rules(vec![PermissionRule {
            source: RuleSource::Folder,
            behavior: Behavior::Ask,
            value: RuleValue::with_content("shell_exec", "git push:*"),
        }]);
        let mut engine = PermissionEngine::with_rules(rules.clone(), false);
        let d = engine.check(&call_bash("git push origin main", None));
        let Decision::Ask { suggestions, .. } = d else {
            panic!("ask 规则应询问: {d:?}");
        };
        assert_eq!(suggestions.len(), 1, "ask 规则 Ask 也带建议");

        // 落同目标的 Session allow → 豁免不再问
        rules.add_runtime(
            RuleValue::with_content("shell_exec", "git push:*"),
            Behavior::Allow,
        );
        engine = PermissionEngine::with_rules(rules, false);
        assert!(matches!(
            engine.check(&call_bash("git push origin main", None)),
            Decision::Allow { .. }
        ));
    }

    #[test]
    fn unmatched_call_is_allowed_with_default_reason() {
        let engine = PermissionEngine::with_rules(RuleSet::default(), false);
        assert_eq!(
            engine.check(&call_read(&[PathBuf::from("/tmp/proj/src/main.rs")])),
            Decision::Allow {
                reason: DecisionReason::Default,
                clearance: Clearance::grant(),
            }
        );
    }

    #[test]
    fn session_ask_rule_makes_the_call_ask() {
        let engine = PermissionEngine::with_rules(RuleSet::default(), false);
        assert!(matches!(
            engine.check(&call_bash("npm run dev", None)),
            Decision::Allow { .. }
        ));
        let mut rules = RuleSet::default();
        rules.add_runtime(
            RuleValue::with_content("shell_exec", "npm run:*"),
            Behavior::Ask,
        );
        let engine = PermissionEngine::with_rules(rules, false);
        assert!(matches!(
            engine.check(&call_bash("npm run dev", None)),
            Decision::Ask { .. }
        ));
    }

    /// 热重载换规则：配置来的规则整份换成新的，审批沉淀的 Session 规则留着，
    /// 免打扰不动——下一次判定就按新规则
    #[test]
    fn replace_rules_swaps_configured_rules_and_keeps_session_rules_and_bypass() {
        let configured =
            |source: RuleSource, behavior: Behavior, value: RuleValue| PermissionRule {
                source,
                behavior,
                value,
            };
        let old = RuleSet::from_rules(vec![configured(
            RuleSource::Global,
            Behavior::Deny,
            RuleValue::with_content("shell_exec", "cargo test:*"),
        )]);
        let mut engine = PermissionEngine::with_rules(old, true);
        engine.apply_approval(&ApprovalDecision::AllowAlways {
            rule: RuleValue::tool("write_file"),
        });

        let fresh = RuleSet::from_rules(vec![
            configured(
                RuleSource::Folder,
                Behavior::Ask,
                RuleValue::with_content("shell_exec", "cargo test:*"),
            ),
            configured(
                RuleSource::Global,
                Behavior::Deny,
                RuleValue::tool("read_file"),
            ),
        ]);
        engine.replace_rules(fresh);

        assert!(engine.snapshot().bypass, "免打扰不动");
        let rules = engine.snapshot().rules;
        assert_eq!(
            rules
                .iter()
                .filter(
                    |rule| rule.source == RuleSource::Session && rule.behavior == Behavior::Allow
                )
                .count(),
            1,
            "审批沉淀只留那一条 Session allow: {rules:?}"
        );
        assert!(
            rules
                .iter()
                .any(|rule| rule.behavior == Behavior::Deny && rule.value.tool_name == "read_file"),
            "新配置的 deny 进来了"
        );
        assert!(
            !rules
                .iter()
                .any(|rule| rule.behavior == Behavior::Deny && rule.value.tool_name == "shell_exec"),
            "旧配置的 deny 不再在"
        );
        // 下一次判定按新规则：旧的 deny 成了 ask；bypass 下 ask 不问、直接放行
        assert!(matches!(
            engine.check(&call_bash("cargo test", None)),
            Decision::Allow { .. }
        ));
        assert!(matches!(
            engine.check(&call_read(&[PathBuf::from("/tmp/proj/src/main.rs")])),
            Decision::Deny { .. }
        ));
    }
}
