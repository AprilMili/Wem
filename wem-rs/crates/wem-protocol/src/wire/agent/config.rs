//! 一个 agent 的配置出线的那一份。
//!
//! 会话行里存的是内核那份 AgentConfig；这里只放客户端真读的几个字段，其余（温度、预算、
//! 工具名单、工作目录、上下文策略、身份段）不出线——要改它们走 agent.config.write，不靠
//! 快照回显。角色（AgentKind）在 wire/agent/kind。
//!
//! 思考档位在这里只放会话级的设定（None = 跟随下层）；生效的是哪一档、它从哪来、
//! 当前模型能选哪些档是名册行（RosterEntryView）的事实，不在配置里重复一份。

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

/// agent.config.read 的返回：wem.json 的 [agent] 段原文（密钥已打码成 ***尾4）。
///
/// 段里是什么形状由用户的文件决定：daemon 不校验、前端保留不认识的字段，
/// 所以只有外层这一个键进类型。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AgentSectionView {
    pub agent: Value,
}

/// agent.config.write 的返回：写完之后生效的默认模型与供应商数。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentConfigSummary {
    pub ok: bool,
    pub model: String,
    pub provider_count: usize,
}

/// 思考档位的线上形状，由低到高。不跑模型的名册行（后台任务）也记 off
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingLevelView {
    #[default]
    Off,
    Low,
    Medium,
    High,
}

/// 生效的思考档从哪来：四层里选中它的那一层。Clamped = 要的那一档模型不支持，被夹到
/// 了最近的可用档（往上没有可用的就退成 off）：夹过的一律出 Clamped，不分哪一层——
/// 全局默认被模型适配也照实标，不静默
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingSourceView {
    Session,
    Model,
    Endpoint,
    /// 会话、模型、端点都没指定，用的是 [agent].thinking
    #[default]
    Global,
    Clamped,
}

/// Agent 配置的线上形状：AgentSnapshot.config。字段都是客户端显示用的
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AgentConfigView {
    pub model: String,
    /// 会话级的思考档位设定：None = 跟随下层（模型 > 端点 > 全局）。生效的那一档在
    /// 名册行（RosterEntryView）上
    #[serde(default)]
    pub thinking: Option<ThinkingLevelView>,
    /// 已启用的可选来源 id。核心来源不需要列出；空列表表示仅使用核心能力。
    #[serde(default)]
    pub enabled_sources: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::{ThinkingLevelView, ThinkingSourceView};
    use serde_json::json;

    /// 档位与来源的线上名是小写（文档示例与前端按它分支），关闭与全局是缺省
    #[test]
    fn thinking_levels_and_sources_are_wire_named_in_snake_case() {
        for (level, wire) in [
            (ThinkingLevelView::Off, "off"),
            (ThinkingLevelView::Low, "low"),
            (ThinkingLevelView::Medium, "medium"),
            (ThinkingLevelView::High, "high"),
        ] {
            assert_eq!(serde_json::to_value(level).unwrap(), json!(wire));
            assert_eq!(
                serde_json::from_value::<ThinkingLevelView>(json!(wire)).unwrap(),
                level
            );
        }
        for (source, wire) in [
            (ThinkingSourceView::Session, "session"),
            (ThinkingSourceView::Model, "model"),
            (ThinkingSourceView::Endpoint, "endpoint"),
            (ThinkingSourceView::Global, "global"),
            (ThinkingSourceView::Clamped, "clamped"),
        ] {
            assert_eq!(serde_json::to_value(source).unwrap(), json!(wire));
            assert_eq!(
                serde_json::from_value::<ThinkingSourceView>(json!(wire)).unwrap(),
                source
            );
        }
        assert_eq!(ThinkingLevelView::default(), ThinkingLevelView::Off);
        assert_eq!(ThinkingSourceView::default(), ThinkingSourceView::Global);
    }
}
