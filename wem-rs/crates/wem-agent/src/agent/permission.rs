//! 权限配置的业务侧：permissions.json 的形状、加载与规则串解析。
//!
//! schema 由后端定义与校验（绝不允许前端随意写入绕过），但文件位置与读盘
//! 是业务的事：内核的引擎只收「已加载的规则 + 加载失败的事实」。规则串的
//! 语法（`ToolName(content)`、转义）是配置文件的语义，也住这里。

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
// 内核求值词汇按原路径转出：业务代码里的 crate::agent::permission::* 继续用
pub use wem_agent_core::agent::permission::{
    ApprovalDecision, Behavior, Clearance, Decision, DecisionReason, PermissionConfigError,
    PermissionEngine, PermissionRule, PermissionSnapshot, RuleSet, RuleSource, RuleUpdate,
    RuleValue, ToolFacts, ToolVerdict, home_dir,
};

/// 配置文件原始结构（字符串列表，未解析成 RuleValue）
///
/// ```json
/// {
///   "bypass": false,
///   "deny":  ["shell_exec(rm -rf:*)", "read_file(.env)"],
///   "ask":   ["shell_exec(npm publish:*)"]
/// }
/// ```
///
/// 没有 allow：引擎缺省放行，常驻 allow 无意义；会话级 allow 来自审批的
///「以后都允许」，只活在内存里。写错键名（比如写了 allow）按解析失败处理——
/// 静默忽略会让用户以为规则生效了
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PermissionConfig {
    /// 免打扰开关：true 时跳过 ask 规则的询问，工具直接放行。deny 规则与
    /// 工具级 Forbid 仍生效——bypass 解决「被打扰」，不是「无约束」。
    /// Global 与 Folder 任一处为 true 即生效
    #[serde(default)]
    pub bypass: bool,
    #[serde(default)]
    pub deny: Vec<String>,
    #[serde(default)]
    pub ask: Vec<String>,
}

impl PermissionConfig {
    /// 从文件加载。文件不存在表示该层没有配置；读取或解析失败必须把
    /// 错误交给引擎，由引擎统一拒绝，不能静默替换成空规则。
    pub fn load(path: &Path) -> Result<Self, PermissionConfigError> {
        match std::fs::read_to_string(path) {
            Ok(content) => parse(path, &content),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(PermissionConfigError {
                path: path.to_path_buf(),
                message: format!("读取失败: {error}"),
            }),
        }
    }

    /// 将两组规则串解析成规则（只有 deny / ask，见结构注释）
    pub fn to_rules(&self, source: RuleSource) -> Vec<PermissionRule> {
        let mut out = Vec::new();
        for s in &self.deny {
            out.push(PermissionRule {
                source,
                behavior: Behavior::Deny,
                value: parse_rule(s),
            });
        }
        for s in &self.ask {
            out.push(PermissionRule {
                source,
                behavior: Behavior::Ask,
                value: parse_rule(s),
            });
        }
        out
    }
}

fn parse(path: &Path, content: &str) -> Result<PermissionConfig, PermissionConfigError> {
    serde_json::from_str(content).map_err(|error| PermissionConfigError {
        path: path.to_path_buf(),
        message: format!("解析失败: {error}"),
    })
}

// ─── 配置路径 ──────────────────────────────────────────────────

/// 全局权限配置：家目录下的 permissions.json。家目录解析不到 = 没有全局配置
pub fn global_config_path() -> Option<PathBuf> {
    home_dir().map(|h| h.join(".wem").join("permissions.json"))
}

/// 文件夹权限配置：工作目录 .wem 下的 permissions.json
pub fn folder_config_path(working_dir: &Path) -> PathBuf {
    working_dir.join(".wem").join("permissions.json")
}

/// 为一个工作目录装配权限引擎：全局 + 文件夹两层配置，加载失败保留错误
///（引擎对非空错误 fail-closed）
pub fn engine_for(working_dir: &Path) -> PermissionEngine {
    let mut config_errors = Vec::new();
    let global = global_config_path()
        .map(|path| match PermissionConfig::load(&path) {
            Ok(config) => config,
            Err(error) => {
                tracing::error!(error = %error, "全局权限配置加载失败");
                config_errors.push(error);
                PermissionConfig::default()
            }
        })
        .unwrap_or_default();
    let folder = match PermissionConfig::load(&folder_config_path(working_dir)) {
        Ok(config) => config,
        Err(error) => {
            tracing::error!(error = %error, "文件夹权限配置加载失败");
            config_errors.push(error);
            PermissionConfig::default()
        }
    };

    let mut rules = Vec::new();
    rules.extend(global.to_rules(RuleSource::Global));
    rules.extend(folder.to_rules(RuleSource::Folder));

    // 任一层写了 bypass 即免打扰（两层是「个人默认 + 文件夹覆盖」，bypass
    // 只有开/关，文件夹想开就开——不存在「被全局关掉」的场景）。
    // 注意这是宽松方向的合并：文件夹文件由仓库内容控制，克隆来的第三方
    // 仓库也能替用户打开免打扰——所以开了要留一条警告痕迹
    let bypass = global.bypass || folder.bypass;
    if bypass {
        tracing::warn!(
            working_dir = %working_dir.display(),
            "权限免打扰（bypass）已开启：ask 规则不再询问；deny 规则仍生效"
        );
    }
    PermissionEngine::from_parts(
        RuleSet::from_rules(rules),
        working_dir,
        config_errors,
        bypass,
    )
}

// ─── 规则串解析 ───────────────────────────────────────────────

/// 解析 "ToolName" 或 "ToolName(content)" → RuleValue
///
/// - 无括号 / 括号不闭合 / 畸形 → tool-wide
/// - 空内容 Tool() 或单独通配 Tool(*) → tool-wide
/// - content 中的括号需转义（\( \)），反斜杠先转（\\）
pub fn parse_rule(s: &str) -> RuleValue {
    let s = s.trim();
    match find_first_unescaped(s, b'(') {
        None => RuleValue::tool(s),
        Some(open) => {
            // 闭合括号须在末尾且在 open 之后
            let close = match find_last_unescaped(s, b')') {
                Some(c) if c > open && c == s.len() - 1 => c,
                _ => return RuleValue::tool(s),
            };
            let tool_name = s[..open].trim();
            if tool_name.is_empty() {
                return RuleValue::tool(s); // "(foo)" 畸形
            }
            let raw = &s[open + 1..close];
            // 空内容或单独通配 → tool-wide
            if raw.is_empty() || raw == "*" {
                return RuleValue::tool(tool_name);
            }
            RuleValue {
                tool_name: tool_name.to_string(),
                rule_content: Some(unescape(raw)),
            }
        }
    }
}

/// 反转义：先还原括号，再还原反斜杠（顺序与 escape 相反）
fn unescape(s: &str) -> String {
    s.replace("\\(", "(")
        .replace("\\)", ")")
        .replace("\\\\", "\\")
}

/// 找第一个未转义的目标字符（前面偶数个反斜杠）。
/// target 为 ASCII，在 UTF-8 中不会出现在多字节序列的续字节位置，字节索引安全。
fn find_first_unescaped(s: &str, target: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    (0..bytes.len())
        .find(|&i| bytes[i] == target && preceding_backslashes(bytes, i).is_multiple_of(2))
}

fn find_last_unescaped(s: &str, target: u8) -> Option<usize> {
    let bytes = s.as_bytes();
    (0..bytes.len())
        .rev()
        .find(|&i| bytes[i] == target && preceding_backslashes(bytes, i).is_multiple_of(2))
}

fn preceding_backslashes(bytes: &[u8], i: usize) -> usize {
    let mut n = 0;
    let mut j = i;
    while j > 0 && bytes[j - 1] == b'\\' {
        n += 1;
        j -= 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_config_is_an_error_not_empty_rules() {
        let error = parse(Path::new(".wem/permissions.json"), "{").unwrap_err();
        assert!(error.message.contains("解析失败"));
    }

    #[test]
    fn a_key_the_engine_does_not_read_is_an_error_not_silently_dropped() {
        let Err(error) = parse(
            Path::new(".wem/permissions.json"),
            r#"{"allow": ["shell_exec(ls)"]}"#,
        ) else {
            panic!("allow 不是配置文件支持的键，应报解析失败");
        };
        assert!(error.message.contains("unknown field"), "{error}");
    }

    #[test]
    fn bypass_flag_parses_and_defaults_off() {
        let on = parse(
            Path::new(".wem/permissions.json"),
            r#"{"bypass": true, "deny": [], "ask": []}"#,
        )
        .unwrap();
        assert!(on.bypass);
        // 旧配置文件没有 bypass 字段 → 关（默认不打扰的行为不变）
        let legacy = parse(Path::new(".wem/permissions.json"), r#"{"deny": []}"#).unwrap();
        assert!(!legacy.bypass);
    }

    #[test]
    fn parse_tool_wide() {
        assert_eq!(parse_rule("Read").rule_content, None);
        assert_eq!(parse_rule("Bash()").rule_content, None);
        assert_eq!(parse_rule("Bash(*)").rule_content, None);
    }

    #[test]
    fn parse_content() {
        let v = parse_rule("Bash(npm install)");
        assert_eq!(v.tool_name, "Bash");
        assert_eq!(v.rule_content.as_deref(), Some("npm install"));
    }

    #[test]
    fn parse_escaped_parens() {
        let v = parse_rule(r#"Bash(python -c "print\(1\)")"#);
        assert_eq!(v.rule_content.as_deref(), Some(r#"python -c "print(1)""#));
    }
}
