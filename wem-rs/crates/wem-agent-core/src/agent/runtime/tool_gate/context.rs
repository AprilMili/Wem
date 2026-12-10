//! 执行上下文：ToolContext 的构造与已放行的调用。

use crate::agent::permission::Clearance;
use crate::agent::tools::{
    AgentToolSet, ToolContext, ToolEntry, ToolEnv, ToolIdent, ToolResources,
};

use super::ask::LoopAskSink;

use super::ToolFootprint;
use super::ToolGate;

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
        working_dir: &std::path::Path,
        scope_id: &str,
        call_id: String,
        clearance: Clearance,
        tool_set: &AgentToolSet,
    ) -> ToolContext {
        let snap = self.context_manager.lock().await.snapshot();
        let scope_cancel = self.runtime.lock().await.scope_cancel.clone();
        ToolContext {
            prompt: self.deps.prompt.clone(),
            ident: ToolIdent {
                call_id,
                scope_id: scope_id.to_string(),
                agent_id: self.agent_name(),
            },
            env: ToolEnv {
                working_dir: working_dir.to_path_buf(),
                cancel: self.cancel.clone(),
                scope_cancel,
                context_used: snap.used,
                context_max: snap.max,
            },
            resources: ToolResources {
                sources: self.deps.tools.clone(),
                history: self.deps.history.clone(),
                visible_sources: std::sync::Arc::new(tool_set.discoverable_source_ids()),
                active_sources: std::sync::Arc::new(tool_set.source_ids()),
                deferred_sources: std::sync::Arc::new(
                    tool_set.deferred_source_ids().iter().cloned().collect(),
                ),
                file_tracker: self.deps.execution.file_tracker.clone(),
                ask: std::sync::Arc::new(LoopAskSink {
                    runtime: self.runtime.clone(),
                    sink: self.deps.sink.clone(),
                    cancel: self.cancel.clone(),
                }),
                snapshot: {
                    // 快照出口：本轮首次编辑时开点、同文件只存一次——存的是
                    // 「本轮起点」的原文（撤销语义 = 退回本轮之前）。开不了点、
                    // 存不进都静默放弃：快照是安全带，不能阻塞编辑本身
                    let store = self.deps.edit_snapshots.clone();
                    let state = self.snapshot_state.clone();
                    std::sync::Arc::new(move |path: &std::path::Path| {
                        let Ok(mut guard) = state.lock() else { return };
                        if guard.is_none() {
                            match store.open_point() {
                                Some(point) => {
                                    *guard = Some((point, std::collections::HashSet::new()))
                                }
                                None => return,
                            }
                        }
                        let Some((point, seen)) = guard.as_mut() else {
                            return;
                        };
                        if !seen.insert(path.to_path_buf()) {
                            return;
                        }
                        store.save_file(point, path);
                    })
                },
            },
            capabilities: self.deps.execution.capabilities.clone(),
            artifacts: self.deps.artifact_store.clone(),
            progress: self.deps.sink.clone(),
            clearance,
        }
    }
}
