//! 会话级设置的投影：一个 agent 的模型选择、会话级思考档位与档位来源。
//!
//! 会话级档位与生效档位/来源是两件事：前者是设置（这里），后者在名册行（session.rs）。

use wem_agent::agent::config::SessionAgentSettings;
use wem_protocol::settings::ThinkingLevelConfig;
use wem_protocol::wire::agent::config::{AgentConfigView, ThinkingSourceView};

/// 一个 agent 的会话级设置 → 线上配置：模型与会话级思考档位都是设置里的写法（None = 跟随
/// 下层）。生效的那一档、来源与能选的档在名册行（session.rs 的 roster_entry_view）
pub(crate) fn agent_config_view(settings: &SessionAgentSettings) -> AgentConfigView {
    let SessionAgentSettings {
        model,
        thinking,
        enabled_sources,
        ..
    } = settings;
    AgentConfigView {
        model: model.clone(),
        thinking: thinking.map(thinking_level_config),
        enabled_sources: enabled_sources.clone(),
    }
}

/// 思考档位四档一一对应
pub(crate) fn thinking_level_config(
    level: wem_agent_core::model::ThinkingLevel,
) -> ThinkingLevelConfig {
    use wem_agent_core::model::ThinkingLevel as Domain;
    match level {
        Domain::Off => ThinkingLevelConfig::Off,
        Domain::Low => ThinkingLevelConfig::Low,
        Domain::Medium => ThinkingLevelConfig::Medium,
        Domain::High => ThinkingLevelConfig::High,
    }
}

/// 生效档位 → 线上的来源五档：被夹过的一律出 clamped（不分哪一层——全局默认被模型
/// 适配也照实标），没夹过按选中的那一层
pub(crate) fn thinking_source_view(
    thinking: &wem_agent::agent::config::EffectiveThinking,
) -> ThinkingSourceView {
    use wem_agent::agent::config::ThinkingLayer as Layer;
    if thinking.is_clamped() {
        return ThinkingSourceView::Clamped;
    }
    match thinking.layer {
        Layer::Session => ThinkingSourceView::Session,
        Layer::Model => ThinkingSourceView::Model,
        Layer::Endpoint => ThinkingSourceView::Endpoint,
        Layer::Global => ThinkingSourceView::Global,
    }
}
