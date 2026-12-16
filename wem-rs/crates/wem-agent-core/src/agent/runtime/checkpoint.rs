//! agent 的快照 — fork 的内存 clone 载体
//!
//! fork 克隆一个 agent 成另一个时，把「持久状态」（身份 / 能力 / 上下文 / 用户
//! 上下文）导出成 AgentCheckpoint，再 from_checkpoint 重建出克隆方的 runtime。
//! 休眠不走这里——休眠是销毁 runtime，状态在 agent_messages 流（键 = agent_id），
//! 唤醒时从流重放。
//!
//! 权限引擎不在快照里：一个会话一份，由装配方持有、每个 agent 共用（审批沉淀
//! 的 AllowAlways / DenyAlways 各处同时看得见）。装进快照就变成了「克隆副本」，
//! 恢复完还得靠事后赋值把副本换掉；恢复入口因此把引擎作为必传参数，「克隆」与
//! 「共享」在同一处说清。
//!
//! 序列化边界：只存持久状态；运行态（取消令牌、审批等待、幂等去重队列、
//! usage/compact 记账）一律不存——它们属于「这一轮」，不是 agent 的持久身份。
//! 执行资源也不存——RuntimeDeps 的全部字段（models / tools / context_max_tokens /
//! execution / hooks / stats / sink / persist_fn / input_persist_fn /
//! history）fork 时从被克隆的那个 agent clone 传入。

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use crate::agent::context::ContextPolicy;
use crate::agent::context::UserContext;
use crate::agent::ledger::LedgerMessage;

use super::agent::{AgentRuntime, RuntimeDeps};
use crate::agent::context::{ContextManager, effective_context_budget_tokens};
use crate::agent::permission::PermissionEngine;

/// agent 的持久状态快照（fork 克隆的载荷）
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentCheckpoint {
    pub id: String,
    pub context: Vec<LedgerMessage>,
    pub policy: ContextPolicy,
    pub user_context: UserContext,
}

impl AgentRuntime {
    /// 导出快照（fork 克隆用）。只碰上下文一把锁：权限引擎不参与克隆，
    /// 恢复时由调用方交出要共享的那一个实例
    pub async fn checkpoint(&self) -> AgentCheckpoint {
        let cm = self.context_manager.lock().await;
        AgentCheckpoint {
            id: self.id.clone(),
            context: cm.checkpoint_messages(),
            policy: cm.policy().clone(),
            user_context: cm.user_context().clone(),
        }
    }

    /// 从快照恢复 runtime（fork：克隆持久身份与上下文，执行资源与权限引擎从
    /// 被克隆方传）。按字段直构（from_parts），不走 new 的默认构造再拆换。
    ///
    /// permission 是必传参数而不是快照字段：两边共享同一个引擎实例这件事，
    /// 只能在构造处表达。先造副本、再由调用方事后覆盖回原有的那一份，
    /// 中间就存在一个没人共享的引擎，而「两条出生路径权限语义一致」只能靠
    /// 注释去提醒
    pub fn from_checkpoint(
        cp: AgentCheckpoint,
        permission: Arc<Mutex<PermissionEngine>>,
        scope_cancel: tokio_util::sync::CancellationToken,
        deps: RuntimeDeps,
        context_policy: Option<crate::agent::context::ContextPolicy>,
    ) -> Self {
        let model_window = deps
            .router
            .resolve(&cp.id)
            .ok()
            .map(|route| route.capabilities.context_window);
        let context_budget_tokens =
            effective_context_budget_tokens(model_window, deps.context_max_tokens);
        let inherited_policy = cp.policy.clone();
        let mut cm = ContextManager::with_max(
            cp.policy,
            context_budget_tokens,
            deps.prompt.clone(),
            deps.probe.clone(),
        );
        cm.set_messages(cp.context);
        cm.set_user_context(cp.user_context);
        AgentRuntime::from_parts(
            crate::agent::runtime::AgentRuntimeInit {
                id: cp.id,
                context_policy,
                window: None,
                permission: Some(permission),
                // from_parts 不读全局策略（快照恢复的 policy 已进 ContextManager）；
                // 这里只需要一个占位，避免把同一份 policy 用两次
                global_policy: inherited_policy,
                initial_context: Vec::new(),
                scope_cancel,
                deps,
            },
            Arc::new(Mutex::new(cm)),
        )
    }
}
