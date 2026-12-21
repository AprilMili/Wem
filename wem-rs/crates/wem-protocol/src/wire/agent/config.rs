//! 一个 agent 的配置出线的那一份。
//!
//! 会话行里存的是内核那份 AgentConfig；这里只放客户端真读的三个字段，其余（温度、预算、
//! 工具名单、工作目录、上下文策略、身份段）不出线——要改它们走 agent.config.write，不靠
//! 快照回显。角色（AgentKind）在 wire/agent/kind。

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

/// Agent 配置的线上形状：AgentSnapshot.config。三个字段都是客户端显示用的
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AgentConfigView {
    pub model: String,
    /// 会话级思考档位（三级配置最细一级：会话 > provider > 全局）。
    /// "off"/"low"/"medium"/"high"；None = 沿用 EndpointConfig 的端点默认值。
    /// 随 agent_joined 事件持久化（会话恢复不掉档）。
    #[serde(default)]
    pub thinking: Option<String>,
    /// 已启用的可选来源 id。核心来源不需要列出；空列表表示仅使用核心能力。
    #[serde(default)]
    pub enabled_sources: Vec<String>,
}

impl Default for AgentConfigView {
    fn default() -> Self {
        Self {
            model: String::new(),
            thinking: None,
            enabled_sources: Vec::new(),
        }
    }
}
