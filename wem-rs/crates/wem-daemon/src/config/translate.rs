//! 配置文件的形状 → 应用层要的配置。
//!
//! 文件的形状（[agent] 段、audio 段、providers 与 mcp_servers 条目）是前端表单与
//! daemon 之间的约定，住在 wem-protocol 的 settings；应用层只认自己那一套词
//!（wem-agent 的 ModelSettings / SessionSettings / AudioConfig / McpServerConfig、
//! catalog 的 EndpointInfo）。这里是唯一的翻译处：解构穷尽（不带 ..），文件里多一个
//! 应用层
//! 可能要用到的字段时，这里先编译不过，逼着决定要不要跟着读。
//!
//! 为什么住在 daemon 而不是 wem-agent：内核不依赖接口层（wem-agent 的
//! tests/dependencies.rs 钉着），读文件、翻译文件形状是应用层的事，协议种类从
//! 配置形状翻成 wem-provider 的词汇。翻译出的
//! ModelSettings 交给 wem-agent 的 CatalogSnapshot::build 造成目录快照，
//! SessionSettings 整份换进句柄

use wem_agent::agent::catalog::model_settings::{CompactionConfig, RouteConfig};
use wem_agent::agent::catalog::{EndpointInfo, ModelInfo, ModelSettings};
use wem_agent::agent::config::ContextLimits;
use wem_agent::agent::hook::{HookConfig, HookEvent};
use wem_agent::agent::prompt::DefaultPrompt;
use wem_agent::agent::sessions::harness::{HarnessConfig, HarnessConfigTable};
use wem_agent::agent::sessions::settings::SessionSettings;
use wem_agent::agent::tools::McpServerConfig;
use wem_agent::audio::{AudioBackend, AudioConfig, AudioProvider};
use wem_agent_core::agent::runtime::{ContextManagerConfig, Prompt, PromptText};
use wem_agent_core::model::{
    ModelCapabilities, ModelCost, ModelInput, ThinkingLevel, ToolUpdateSupport,
};
use wem_protocol::settings;
use wem_provider::ModelApiKind;

// ─── agent 段 ─────────────────────────────────────────────────

/// [agent] 段 → 模型目录的设置。只搬目录要用的那部分：端点、路由、压缩模型、
/// 生成参数的全局默认
pub(crate) fn model_settings(s: &settings::AgentSettings) -> ModelSettings {
    let settings::AgentSettings {
        model,
        routes,
        compaction,
        max_tokens,
        thinking,
        thinking_budget,
        custom_headers,
        endpoints,
        temperature,
        shell: _,
        budget_tokens: _,
        mcp_servers: _,
        hooks: _,
        max_sub_agents: _,
        idle_timeout_secs: _,
        context_limits: _,
        context: _,
        tool_schema_budget_tokens: _,
        harness: _,
    } = s;
    ModelSettings {
        model: model.clone(),
        routes: routes
            .iter()
            .map(|(name, route)| {
                (
                    name.clone(),
                    RouteConfig {
                        endpoints: route.endpoints.clone(),
                    },
                )
            })
            .collect(),
        compaction: CompactionConfig {
            model: compaction.model.clone(),
        },
        max_tokens: *max_tokens,
        temperature: *temperature,
        thinking: thinking_level(*thinking),
        thinking_budget: *thinking_budget,
        custom_headers: custom_headers.clone(),
        endpoints: endpoints.iter().map(endpoint).collect(),
        // 图片降级文案是模型可见的话：产品只有默认文案这一套，从它取
        no_vision_text: Some(DefaultPrompt.text(PromptText::NoVisionSupport)),
    }
}

/// [agent] 段 → 产品的会话设置：钩子、池上限、空闲超时、额度、上下文管理器的配置与
/// 工具声明预算、harness 表、shell
pub(crate) fn session_settings(s: &settings::AgentSettings) -> SessionSettings {
    let settings::AgentSettings {
        model: _,
        routes: _,
        compaction: _,
        max_tokens: _,
        max_sub_agents,
        idle_timeout_secs,
        thinking: _,
        thinking_budget: _,
        custom_headers: _,
        hooks,
        endpoints: _,
        context_limits,
        context,
        tool_schema_budget_tokens,
        temperature: _,
        shell,
        budget_tokens,
        mcp_servers: _,
        harness,
    } = s;
    SessionSettings {
        hooks: hooks.iter().map(hook).collect(),
        max_sub_agents: *max_sub_agents,
        idle_timeout_secs: *idle_timeout_secs,
        context_limits: context_limits_view(context_limits),
        context: context_manager_config(context),
        tool_schema_budget_tokens: *tool_schema_budget_tokens,
        harness: harness_configs(harness),
        shell: shell.clone(),
        budget_tokens: *budget_tokens,
    }
}

/// [agent].endpoints 条目 → 端点的内核形状
pub(crate) fn endpoint(info: &settings::EndpointInfo) -> EndpointInfo {
    let settings::EndpointInfo {
        id,
        name,
        base_url,
        protocol,
        api_key,
        env_key,
        thinking,
        thinking_budget,
        max_tokens,
        temperature,
        http_headers,
        env_http_headers,
        models,
        allow_empty_signature,
    } = info;
    EndpointInfo {
        id: id.clone(),
        name: name.clone(),
        base_url: base_url.clone(),
        protocol: wire_api(*protocol),
        api_key: api_key.clone(),
        env_key: env_key.clone(),
        thinking: thinking.map(thinking_level),
        thinking_budget: *thinking_budget,
        max_tokens: *max_tokens,
        temperature: *temperature,
        http_headers: http_headers.clone(),
        env_http_headers: env_http_headers.clone(),
        models: models.iter().map(model_info).collect(),
        allow_empty_signature: *allow_empty_signature,
    }
}

/// 模型条目：一份译成一份，能力声明不丢（缺整块到注册时按模型点名报错）
fn model_info(model: &settings::ModelInfo) -> ModelInfo {
    ModelInfo {
        id: model.id.clone(),
        thinking: model.thinking.map(thinking_level),
        capabilities: model
            .capabilities
            .as_ref()
            .map(|capabilities| ModelCapabilities {
                context_window: capabilities.context_window,
                max_output: capabilities.max_output,
                input: ModelInput {
                    text: capabilities.input.text,
                    image: capabilities.input.image,
                },
                thinking_levels: capabilities
                    .thinking_levels
                    .iter()
                    .map(|level| thinking_level(*level))
                    .collect(),
                cost: ModelCost {
                    input_per_million: capabilities.cost.input_per_million,
                    output_per_million: capabilities.cost.output_per_million,
                },
                tool_updates: tool_update_support(capabilities.tool_updates),
            }),
    }
}

fn tool_update_support(mode: settings::ToolUpdateConfig) -> ToolUpdateSupport {
    match mode {
        settings::ToolUpdateConfig::None => ToolUpdateSupport::None,
        settings::ToolUpdateConfig::AdditionOnly => ToolUpdateSupport::AdditionOnly,
    }
}

/// 思考档位四档一一对应（配置文件的形状 → 内核的词汇）
fn thinking_level(level: settings::ThinkingLevelConfig) -> ThinkingLevel {
    match level {
        settings::ThinkingLevelConfig::Off => ThinkingLevel::Off,
        settings::ThinkingLevelConfig::Low => ThinkingLevel::Low,
        settings::ThinkingLevelConfig::Medium => ThinkingLevel::Medium,
        settings::ThinkingLevelConfig::High => ThinkingLevel::High,
    }
}

/// 协议族三档一一对应（探测表单里的值也从这里过）
pub(crate) fn wire_api(wire: settings::ModelApiKind) -> ModelApiKind {
    match wire {
        settings::ModelApiKind::Chat => ModelApiKind::Chat,
        settings::ModelApiKind::Responses => ModelApiKind::Responses,
        settings::ModelApiKind::AnthropicMessages => ModelApiKind::AnthropicMessages,
    }
}

fn hook(config: &settings::HookConfig) -> HookConfig {
    let settings::HookConfig {
        event,
        command,
        matcher,
    } = config;
    HookConfig {
        event: match event {
            settings::HookEvent::PreToolUse => HookEvent::PreToolUse,
            settings::HookEvent::PostToolUse => HookEvent::PostToolUse,
            settings::HookEvent::Stop => HookEvent::Stop,
        },
        command: command.clone(),
        matcher: matcher.clone(),
    }
}

fn context_limits_view(limits: &settings::ContextLimits) -> ContextLimits {
    let settings::ContextLimits {
        main_max_tokens,
        sub_agent_max_tokens,
    } = limits;
    ContextLimits {
        main_max_tokens: *main_max_tokens,
        sub_agent_max_tokens: *sub_agent_max_tokens,
    }
}

// ─── harness 配置 ─────────────────────────────────────────────

/// harness 配置表 → 内核要的那一份。名字原样带过去：它就是 spawn_agent 写的那个词
fn harness_configs(table: &settings::HarnessConfigTable) -> HarnessConfigTable {
    HarnessConfigTable::new(
        table
            .iter()
            .map(|(name, config)| (name.clone(), harness_config(config)))
            .collect(),
    )
}

/// 一套 harness 配置：装配用得上的那几样搬过去
pub(crate) fn harness_config(config: &settings::HarnessConfig) -> HarnessConfig {
    let settings::HarnessConfig {
        model,
        thinking,
        tools,
        prompt,
        budget_tokens,
    } = config;
    HarnessConfig {
        model: model.clone(),
        thinking: thinking.map(thinking_level),
        tools: tools.clone(),
        prompt: prompt.clone(),
        budget_tokens: *budget_tokens,
    }
}

fn context_manager_config(config: &settings::ContextManagerConfig) -> ContextManagerConfig {
    let settings::ContextManagerConfig {
        compact_threshold,
        compact_keep_tail,
        compact_max_retries,
        include_environment,
    } = config;
    ContextManagerConfig {
        compact_threshold: *compact_threshold,
        compact_keep_tail: *compact_keep_tail,
        compact_max_retries: *compact_max_retries,
        include_environment: *include_environment,
    }
}

// ─── MCP 与语音 ───────────────────────────────────────────────

fn mcp_server(config: &settings::McpServerConfig) -> McpServerConfig {
    let settings::McpServerConfig {
        name,
        command,
        args,
        env,
        url,
        headers,
    } = config;
    McpServerConfig {
        name: name.clone(),
        command: command.clone(),
        args: args.clone(),
        env: env.clone(),
        url: url.clone(),
        headers: headers.clone(),
    }
}

pub(crate) fn mcp_servers(configs: &[settings::McpServerConfig]) -> Vec<McpServerConfig> {
    configs.iter().map(mcp_server).collect()
}

/// audio 段 → 内核的转写配置。display name 是表单的事，内核按 id 认后端
pub(crate) fn audio_config(config: &settings::AudioConfig) -> AudioConfig {
    let settings::AudioConfig { default, providers } = config;
    AudioConfig {
        default: default.clone(),
        providers: providers
            .iter()
            .map(|provider| {
                let settings::AudioProvider {
                    id,
                    name: _,
                    wire,
                    base_url,
                    api_key,
                    env_key,
                    model,
                } = provider;
                AudioProvider {
                    id: id.clone(),
                    wire: match wire {
                        settings::AudioBackend::Openai => AudioBackend::Openai,
                        settings::AudioBackend::Local => AudioBackend::Local,
                    },
                    base_url: base_url.clone(),
                    api_key: api_key.clone(),
                    env_key: env_key.clone(),
                    model: model.clone(),
                }
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn declared(tool_updates: Option<&str>) -> settings::ModelInfo {
        let mut capabilities = serde_json::json!({
            "context_window": 128_000,
            "max_output": 8_192,
            "input": { "text": true, "image": false },
            "thinking_levels": [],
            "cost": { "input_per_million": 0.0, "output_per_million": 0.0 }
        });
        if let Some(mode) = tool_updates {
            capabilities["tool_updates"] = serde_json::json!(mode);
        }
        serde_json::from_value(serde_json::json!({
            "id": "m",
            "capabilities": capabilities,
        }))
        .expect("能力声明合法")
    }

    #[test]
    fn model_capabilities_carry_tool_updates() {
        assert_eq!(
            model_info(&declared(Some("addition_only")))
                .capabilities
                .expect("能力")
                .tool_updates,
            ToolUpdateSupport::AdditionOnly
        );
        assert_eq!(
            model_info(&declared(None))
                .capabilities
                .expect("能力")
                .tool_updates,
            ToolUpdateSupport::None
        );
    }
}
