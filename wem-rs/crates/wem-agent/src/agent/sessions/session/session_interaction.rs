//! 审批与提问：权限快照、决定路由、规则与上下文配置的热重载、用户上下文
//!
//! 变化的理由：人机协作的交互形态会变（审批、提问、环境上下文）。挂起者可能
//! 是主 agent，也可能是任一子 agent——approval_id 是唯一路由键。命中、取槽、
//! 运行态复位与送回执都在内核（AgentRuntime::resolve_approval / resolve_question）；
//! 这里只做租约、按成员表找挂起者、把内核的错误翻成会话的对外错误

use std::sync::Arc;

use tokio::sync::Mutex;

use crate::agent::permission::{ApprovalDecision, Decision, PermissionEngine, ToolFacts};
use crate::agent::runtime::{
    AgentRuntime, ContextManagerConfig, InteractionError, PendingInteraction, UserContext,
};
use crate::agent::sessions::types::{
    ResolvePermissionError, ResolveQuestionError, UpdateContextError,
};
use crate::agent::tools::ToolRegistry;
use crate::agent::tools::question::QuestionReply;

use super::state::Session;

impl Session {
    /// 会话权限快照（/permissions 命令用）：规则（deny 组在前、组内按来源
    /// 优先级）+ 免打扰开关
    pub async fn list_permissions(&self) -> crate::agent::permission::PermissionSnapshot {
        let runtime = self.runtime();
        let permission = runtime.lock().await.permission();
        permission.lock().await.snapshot()
    }

    // ─── 规则热重载 ─────────────────────────────

    /// 配置热重载（SessionRegistry::reload 对每个会话调一次）：按主 agent 的工作目录
    /// 重新读盘装一份新引擎，把它的规则推进会话的引擎——主与子共用这一份，推一次
    /// 即可；审批沉淀（Session 规则）与免打扰开关不动。再把挂着等用户点头的审批按
    /// 新规则重判：新规则已经放行或拒绝的不再等用户，仍要问的照旧挂着
    pub(crate) async fn reload_permission_rules(&self) {
        let runtime = self.runtime();
        let (working_dir, permission) = {
            let rt = runtime.lock().await;
            (rt.working_dir.clone(), rt.permission())
        };
        let fresh = crate::agent::permission::engine_for(&working_dir);
        permission.lock().await.replace_rules(fresh.rules().clone());
        let mut runtimes = self.sub_runtimes().await;
        runtimes.insert(0, runtime);
        for runtime in runtimes {
            rejudge_pending_approval(&runtime, &permission, &self.deps.tools).await;
        }
    }

    /// 配置热重载（SessionRegistry::reload 对每个会话调一次）：把新的上下文管理器
    /// 配置推给每个成员的管理器——主与子各一份，各推一次。线换了在途的压缩结果
    /// 作废；审批沉淀与免打扰开关不动（那是权限引擎的事）
    pub(crate) async fn reload_context_config(&self, config: ContextManagerConfig) {
        let mut runtimes = self.sub_runtimes().await;
        runtimes.insert(0, self.runtime());
        for runtime in runtimes {
            let manager = runtime.lock().await.context_handle();
            manager.reconfigure(config).await;
        }
    }

    // ─── 挂起交互的决定路由 ─────────────────────

    /// 审批决定路由：挂起者可能是主 agent，也可能是任一子 agent。
    /// approval_id 是唯一路由键；成员表里谁挂着这一条就送给谁，都没挂着报没有
    pub async fn resolve_permission(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<(), ResolvePermissionError> {
        // 会话正在关：这一轮的等待端随之不在，与回执送不出去同一档
        let _lease = self
            .work_lease()
            .await
            .ok_or(ResolvePermissionError::ApprovalChannelClosed)?;
        // 候选 runtime：主 agent 排在最前（它最常挂起，命中就不必走后面的）
        let mut runtimes = self.sub_runtimes().await;
        runtimes.insert(0, self.runtime());
        for runtime in runtimes {
            let mut rt = runtime.lock().await;
            match rt.resolve_approval(approval_id, decision.clone()) {
                Ok(()) => return Ok(()),
                Err(InteractionError::NoPendingApproval) => continue,
                Err(error) => return Err(error.into()),
            }
        }
        Err(ResolvePermissionError::NoPendingApproval)
    }

    /// 回答提问（ask_user 的回执入口，RPC session.resolve_question 调用）：
    /// reply = 每问的答案（按 id 映射）+ 结束原因。结束原因原样带给等待端：
    /// 「用户作答」「超时自动继续」「用户放弃」在工具结果里必须可分辨。
    /// 工具只给主 agent，挂起槽只在主 runtime——不必像审批那样遍历成员表
    pub async fn resolve_question(&self, reply: QuestionReply) -> Result<(), ResolveQuestionError> {
        // 会话正在关：与审批同一条判据、同一档报法
        let _lease = self
            .work_lease()
            .await
            .ok_or(ResolveQuestionError::QuestionChannelClosed)?;
        self.runtime()
            .lock()
            .await
            .resolve_question(reply)
            .map_err(ResolveQuestionError::from)
    }

    // ─── 环境上下文 ─────────────────────────────

    /// 用户上下文更新：只动主 agent——子 agent 有自己的运行时，不共享这份临时环境
    pub async fn update_user_context(&self, ctx: UserContext) -> Result<(), UpdateContextError> {
        let _lease = self
            .work_lease()
            .await
            .ok_or(UpdateContextError::SessionClosing)?;
        self.runtime().lock().await.set_user_context(ctx);
        Ok(())
    }
}

/// 挂起的审批按新规则重判：放行送 AllowOnce（不落规则）、拒绝送 Deny、仍要问就不动。
/// 等待端可能刚超时离开，送不出去不算错——那条审批本来就已经收尾
async fn rejudge_pending_approval(
    runtime: &Arc<Mutex<AgentRuntime>>,
    permission: &Arc<Mutex<PermissionEngine>>,
    registry: &ToolRegistry,
) {
    // 运行时锁只包取快照这一下：引擎锁在它之外拿，两把锁不嵌套
    let (request, working_dir) = {
        let rt = runtime.lock().await;
        match rt.pending_interaction.view() {
            Some(PendingInteraction::Approval { request, .. }) => {
                (request.clone(), rt.working_dir.clone())
            }
            _ => return,
        }
    };
    let Some(entry) = registry.get(&request.tool_name) else {
        return;
    };
    let paths = entry.path_targets(&request.args, &working_dir);
    let command = entry.command_target(&request.args);
    let verdict = match permission.lock().await.check(&ToolFacts {
        name: &request.tool_name,
        paths: &paths,
        command: command.as_deref(),
        provider_verdict: entry.provider_verdict.clone(),
    }) {
        Decision::Allow { .. } => ApprovalDecision::AllowOnce,
        Decision::Deny { .. } => ApprovalDecision::Deny,
        Decision::Ask { .. } => return,
    };
    let _ = runtime
        .lock()
        .await
        .resolve_approval(&request.approval_id, verdict);
}
