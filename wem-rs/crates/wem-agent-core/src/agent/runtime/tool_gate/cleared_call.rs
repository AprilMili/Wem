//! 执行上下文：ToolContext 的构造与已放行的调用。

use crate::agent::events::event_stream::AgentEventStream;
use crate::agent::permission::Clearance;
use crate::agent::tools::{
    AgentToolSet, ContextFacts, ToolContext, ToolEntry, ToolEnv, ToolIdent, ToolResources,
};

use super::ask::LoopAskSink;
use super::gate::ToolGate;
use super::outcome::ToolFootprint;

/// 过了权限门、可以执行的一次调用。字段私有：只有本模块的判定步骤能造出来，
/// 执行函数要求它，等于要求「先过权限门」
pub(crate) struct ClearedCall<'a> {
    /// 权限引擎为这次调用签发的放行凭据（执行上下文的构造前提）
    pub(super) clearance: Clearance,
    pub(super) entry: &'a ToolEntry,
    /// 调用 id（结果与调用配对）
    pub(super) id: String,
    pub(super) args: serde_json::Value,
    /// 名字 / 参数被自动纠正过时的说明，执行后随结果回灌模型
    pub(super) note: Option<String>,
    pub(super) footprint: ToolFootprint,
}

impl ClearedCall<'_> {
    pub(super) fn name(&self) -> &str {
        &self.entry.spec.name
    }
}

impl ToolGate {
    /// 构造工具执行上下文。凭据是构造前提——拿不到权限门的放行，就造不出上下文
    pub(super) async fn build_tool_context(
        &self,
        context: &ContextFacts,
        working_dir: &std::path::Path,
        scope_id: &str,
        call_id: String,
        clearance: Clearance,
        tool_set: &AgentToolSet,
        has_vision: bool,
    ) -> ToolContext {
        let report = self.context_manager.report().await;
        let (scope_cancel, agent_id) = {
            let rt = self.runtime.lock().await;
            (rt.scope_cancel.clone(), rt.agent_name())
        };
        let sink: std::sync::Arc<AgentEventStream> = self.components.sink.clone();
        ToolContext {
            ident: ToolIdent {
                call_id,
                scope_id: scope_id.to_string(),
                agent_id,
            },
            env: ToolEnv {
                working_dir: working_dir.to_path_buf(),
                has_vision,
                cancel: self.cancel.clone(),
                scope_cancel,
                context_used: report.used.total,
                context_max: report.budget_tokens,
            },
            resources: ToolResources {
                sources: self.components.tools.clone(),
                visible_sources: std::sync::Arc::new(tool_set.discoverable_source_ids()),
                active_sources: std::sync::Arc::new(tool_set.source_ids()),
                deferred_sources: std::sync::Arc::new(
                    tool_set.deferred_source_ids().iter().cloned().collect(),
                ),
                ask: std::sync::Arc::new(LoopAskSink {
                    runtime: self.runtime.clone(),
                    sink: sink.clone(),
                    cancel: self.cancel.clone(),
                }),
            },
            capabilities: self.components.execution.capabilities.clone(),
            artifacts: self.components.artifacts.clone(),
            progress: sink,
            clearance,
            context: context.clone(),
        }
    }
}
