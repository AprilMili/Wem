//! 配置文件的形状 → 内核要的配置。
//!
//! 文件的形状（[agent] 段、audio 段、providers 与 mcp_servers 条目）是前端表单与
//! daemon 之间的约定，住在 wem-protocol 的 settings；内核只认自己那一套词
//! （wem-agent 的 AgentSettings / AudioConfig / McpServerConfig、endpoint 的
//! EndpointInfo）。这里是唯一的翻译处：解构穷尽（不带 ..），文件里多一个内核
//! 可能要用到的字段时，这里先编译不过，逼着决定要不要跟着读。

use wem_agent::agent::context::ContextPolicy;
use wem_agent::agent::endpoints::{EndpointInfo, ModelInfo};
use wem_agent::agent::harness::{HarnessConfig, HarnessConfigTable};
use wem_agent::agent::hook::{HookConfig, HookEvent};
use wem_agent::agent::settings::{AgentSettings, ContextLimits};
use wem_agent::agent::tools::McpServerConfig;
use wem_agent::audio::{AudioBackend, AudioConfig, AudioProvider};
use wem_agent_core::agent::{ModelCapabilities, ModelCost, ModelInput};
use wem_agent_core::model_api::ModelApiKind;
use wem_protocol::settings;

// ─── agent 段 ─────────────────────────────────────────────────

/// [agent] 段 → 内核的全局配置。只搬内核要用的那部分：shell、fallback_model、
/// budget_tokens、mcp_servers、temperature 由 daemon 自己消费（会话默认值、
/// MCP 对齐、探测），内核看不到它们
pub(crate) fn agent_settings(s: &settings::AgentSettings) -> AgentSettings {
    let settings::AgentSettings {
        model,
        routes,
        compaction,
        default_model,
        max_tokens,
        max_sub_agents,
        idle_timeout_secs,
        reasoning_effort,
        thinking_enabled,
        thinking_budget,
        custom_headers,
        hooks,
        endpoints,
        provider: provider_choice,
        context_limits,
        context_policy,
        temperature: _,
        shell: _,
        fallback_model: _,
        budget_tokens: _,
        mcp_servers: _,
        harness,
    } = s;
    AgentSettings {
        model: model.clone(),
        routes: routes
            .iter()
            .map(|(name, route)| {
                (
                    name.clone(),
                    wem_agent::agent::settings::RouteConfig {
                        endpoints: route.endpoints.clone(),
                    },
                )
            })
            .collect(),
        compaction: wem_agent::agent::settings::CompactionConfig {
            model: compaction.model.clone(),
        },
        default_model: default_model.clone(),
        max_tokens: *max_tokens,
        max_sub_agents: *max_sub_agents,
        idle_timeout_secs: *idle_timeout_secs,
        reasoning_effort: reasoning_effort.clone(),
        thinking_enabled: *thinking_enabled,
        thinking_budget: *thinking_budget,
        custom_headers: custom_headers.clone(),
        hooks: hooks.iter().map(hook).collect(),
        endpoints: endpoints.iter().map(endpoint).collect(),
        provider: provider_choice.clone(),
        context_limits: context_limits_view(context_limits),
        context_policy: context_policy_view(context_policy),
        harness: harness_configs(harness),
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
        reasoning_effort,
        thinking_enabled,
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
        reasoning_effort: reasoning_effort.clone(),
        thinking_enabled: *thinking_enabled,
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
                reasoning: capabilities.reasoning,
                thinking_levels: capabilities.thinking_levels.clone(),
                cost: ModelCost {
                    input_per_million: capabilities.cost.input_per_million,
                    output_per_million: capabilities.cost.output_per_million,
                },
            }),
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
fn harness_config(config: &settings::HarnessConfig) -> HarnessConfig {
    let settings::HarnessConfig {
        model,
        tools,
        prompt,
        budget_tokens,
        compact_threshold,
        compaction,
        // 这三样还没有旋钮（并发上限、热区下限在内核是常量）：先只做形状与校验
        hot_window_floor_tokens: _,
        max_tool_concurrency: _,
        sub_agent_concurrency: _,
    } = config;
    HarnessConfig {
        model: model.clone(),
        tools: tools.clone(),
        prompt: prompt.clone(),
        budget_tokens: *budget_tokens,
        compact_threshold: *compact_threshold,
        compaction: compaction.clone(),
    }
}

fn context_policy_view(policy: &settings::ContextPolicy) -> ContextPolicy {
    let settings::ContextPolicy {
        compact_threshold,
        compact_model,
        compact_keep_tail,
        compact_max_retries,
        memory_auto_retrieve,
        include_environment,
        tool_schema_budget,
    } = policy;
    ContextPolicy {
        compact_threshold: *compact_threshold,
        compact_model: compact_model.clone(),
        compact_keep_tail: *compact_keep_tail,
        compact_max_retries: *compact_max_retries,
        memory_auto_retrieve: *memory_auto_retrieve,
        include_environment: *include_environment,
        tool_schema_budget: *tool_schema_budget,
    }
}

// ─── MCP 与语音 ───────────────────────────────────────────────

/// mcp_servers 条目 → 连接用的启动配置
pub(crate) fn mcp_server(config: &settings::McpServerConfig) -> McpServerConfig {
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
