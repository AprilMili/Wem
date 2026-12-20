//! create_agent — 装配入口：配置 + 出生事实 + 装配环境 → 能跑的 AgentRuntime。
//!
//! 只做装配，不做校验：harness 预设的叠加与校验在调用方（harness::apply_to）
//! 之前完成，到这里的事实都已定。压缩策略按名字在这里取实现；压缩模型接口
//! 不在这里定格——上下文管理器每次触发时从快照读

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use wem_agent_core::agent::message::AgentMessage;
use wem_agent_core::agent::runtime::{AgentRuntime, AgentRuntimeInit, RuntimeDeps, UserContext};

use crate::agent::context::ContextManagerDeps;
use crate::agent::context::compaction::{CompactionStrategy, ThresholdStrategy};
use crate::agent::sessions::agent_tools::SessionToolSurface;
use crate::agent::sessions::runtime_config;
use crate::agent::{AgentKind, config::AgentConfig};

use super::defaults::ByNameSelector;
use super::env::AssemblyEnv;

/// 出生事实里不属于配置的那部分：这个 agent 是谁、从哪来、带着什么起步
pub struct AgentIdentity {
    /// runtime 的 id：主 agent 恒为 MAIN_AGENT_ID，子 agent 是自己的 id
    pub id: String,
    /// 上级关联键：子 agent 给自己的 id，主 agent 为 None（内核据此知道它没有上级）
    pub agent_key: Option<String>,
    /// 角色：决定上下文额度取哪一档、工具面拿哪一份
    pub kind: AgentKind,
    /// 出生时的初始消息：重放产物、派发任务书或 fork 带来的上下文
    pub initial_context: Vec<AgentMessage>,
    /// 出生时的用户上下文：fork 从被克隆方带来，新建给默认值
    pub user_context: UserContext,
    /// 会话级取消令牌：销毁作用域时取消，本轮的令牌从它派生
    pub scope_cancel: CancellationToken,
}

/// 装配一个 agent：内核默认值打底，产品交齐的字段盖上去，出生。
/// 没有失败路径：到这里的配置已经定稿，取名（压缩策略）失败只可能是库里被手改，
/// 退回默认并留痕（compaction_strategy_of）
pub fn create_agent(
    config: &AgentConfig,
    identity: AgentIdentity,
    env: &AssemblyEnv,
) -> AgentRuntime {
    let settings = runtime_config::load(&env.settings);
    // 两档额度在这里定档：内核只收算好的一个数
    let context_max_tokens = settings.context_limits.max_tokens_for(identity.kind);
    let window = settings.catalog.resolve_window(&config.model).1;
    let selector = env
        .selector
        .clone()
        .unwrap_or_else(|| Arc::new(ByNameSelector::new(config.clone(), settings.clone())));
    let context_factory = Arc::new(ContextManagerDeps {
        prompt: env.prompt.clone(),
        probe: env.probe.clone(),
        // 与 RuntimeDeps.recorder 是同一个实例：消息记录只有这一条写路径
        recorder: env.recorder.clone(),
        snapshot: env.settings.clone(),
        compaction: compaction_strategy_of(config),
    });
    let mut deps = RuntimeDeps::new(selector, context_factory, env.prompt.clone());
    deps.agent_id = identity.agent_key.clone();
    deps.working_dir = config.working_dir.clone();
    deps.budget_tokens = config.budget_tokens;
    deps.context_max_tokens = context_max_tokens;
    deps.allowed_tools = config.allowed_tools.clone();
    deps.system_prompt_override = config.system_prompt_override.clone();
    deps.permission = env.permission.clone();
    deps.tools = env.tools.clone();
    deps.execution = env.execution.clone();
    deps.artifact_store = env.artifacts.clone();
    deps.hooks = env.hooks.clone();
    deps.stats = env.stats.clone();
    deps.sink = env.sink.clone();
    deps.surface = Arc::new(SessionToolSurface::new(
        env.enabled_sources.clone(),
        identity.kind,
    ));
    deps.recorder = env.recorder.clone();
    AgentRuntime::new(AgentRuntimeInit {
        id: identity.id,
        context_policy: config.context_policy.clone(),
        window,
        global_policy: env.global_policy.clone(),
        user_context: identity.user_context,
        initial_context: identity.initial_context,
        scope_cancel: identity.scope_cancel,
        deps,
    })
}

/// 压缩策略按 agent 自己那份配置选：harness 配置在装配时把名字落在这里，
/// 没配就是阈值策略。名字认不出来只可能是手改了库里的行，退回默认并留痕
fn compaction_strategy_of(agent_config: &AgentConfig) -> Arc<dyn CompactionStrategy> {
    let Some(name) = agent_config.compaction_strategy.as_deref() else {
        return Arc::new(ThresholdStrategy::default());
    };
    crate::agent::harness::compaction_strategy(name).unwrap_or_else(|| {
        tracing::warn!(strategy = name, "不认识的压缩策略名，退回阈值策略");
        Arc::new(ThresholdStrategy::default())
    })
}
