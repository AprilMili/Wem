//! create_agent — 产品的装配配方：配置 + 出生事实 + 组件集 → 能跑的 Agent。
//!
//! 只做装配，不做校验：harness 预设的叠加与校验在调用方（sessions::harness::apply_to）
//! 之前完成，到这里的事实都已定。组件集由调用方造齐（SessionRegistry 与子 agent 池各自
//! 填会话级的几项与本 agent 的记录器 / 事件流 / 工具面）；这里把配置与出生事实翻成
//! 内核的出生档案，调 Agent::assemble。这一层不认识产品：会话依赖（SessionDeps）
//! 只在 sessions 里出现，上下文管理器工厂因此住在 SessionDeps 上
//! （SessionDeps::context_factory）；压缩模型接口不在这里定格——上下文管理器每次
//! 触发时从目录快照读

use tokio_util::sync::CancellationToken;
use wem_agent_core::agent::message::AgentMessage;
use wem_agent_core::agent::runtime::{
    Agent, AgentProfile, ComponentSet, ContextPolicy, UserContext,
};

use crate::agent::config::AgentConfig;

/// 出生事实里不属于配置的那部分：这个 agent 是谁、从哪来、带着什么起步，
/// 外加装配时算好的几个数（内核只收算好的数，不认识额度档位与目录）
pub struct AgentIdentity {
    /// runtime 的 id：主 agent 恒为 MAIN_AGENT_ID，子 agent 是自己的 id
    pub id: String,
    /// 上级关联键：子 agent 给自己的 id，主 agent 为 None（内核据此知道它没有上级）
    pub agent_key: Option<String>,
    /// 出生时的初始消息：重放产物、派发任务书或 fork 带来的上下文
    pub initial_context: Vec<AgentMessage>,
    /// 出生时的用户上下文：fork 从被克隆方带来，新建给默认值
    pub user_context: UserContext,
    /// 会话级取消令牌：销毁作用域时取消，本轮的令牌从它派生
    pub scope_cancel: CancellationToken,
    /// 按角色选好档的上下文额度上限
    pub context_max_tokens: Option<u32>,
    /// 上下文策略的全局默认（AgentConfig.context_policy 为空时用它）；fork 带父的生效策略
    pub global_policy: ContextPolicy,
}

/// 装配一个 agent：配置与出生事实翻成出生档案，交给内核的 Agent::assemble。
/// 没有失败路径：到这里的配置已经定稿
pub fn create_agent(
    config: &AgentConfig,
    identity: AgentIdentity,
    components: ComponentSet,
) -> Agent {
    Agent::assemble(
        components,
        AgentProfile {
            id: identity.id,
            agent_id: identity.agent_key,
            working_dir: config.working_dir.clone(),
            budget_tokens: config.budget_tokens,
            context_max_tokens: identity.context_max_tokens,
            allowed_tools: config.allowed_tools.clone(),
            system_prompt_override: config.system_prompt_override.clone(),
            // 会话覆盖优先，没有就用全局默认：档案只收生效的那一份，内核不再合流
            context_policy: config
                .context_policy
                .clone()
                .unwrap_or(identity.global_policy),
            user_context: identity.user_context,
            initial_context: identity.initial_context,
            scope_cancel: identity.scope_cancel,
        },
    )
}
