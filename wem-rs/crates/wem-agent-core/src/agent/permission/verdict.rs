//! 工具调用的风险结论。
//!
//! 该类型属于检查域，不属于工具声明。工具只负责交出路径、命令和来源
//! 提示；如何合并与裁决由 PermissionEngine 完成。

#[derive(Debug, Clone)]
pub enum ToolVerdict {
    /// 硬阻断，任何规则都不能豁免。
    Forbid { reason: String },
    /// 需要用户确认；Session allow 可按 allow_key 豁免——豁免键是本次调用的
    /// 可匹配值之一，规则内容与它字面相等即命中（见 engine 的 RuleMatcher）
    Confirm { reason: String, allow_key: String },
}
