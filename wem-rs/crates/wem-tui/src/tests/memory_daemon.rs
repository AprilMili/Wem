//! MemoryDaemon — DaemonApi 的内存实现（测试用，不连网）
//!
//! 包装 AgentRuntime，让 App 的单测不依赖真实 daemon。
//! 与 crate::ws_client::AgentClient（WS 实现）实现同一个 DaemonApi。

use std::sync::Arc;

use async_trait::async_trait;
use tokio::sync::broadcast;

use wem_agent::agent::SessionRegistry;
use wem_protocol::wire::agent::event::AgentEvent;
use wem_protocol::wire::agent::permission::ApprovalDecisionView;
use wem_protocol::wire::agent::rewind::RewindPointView;
use wem_protocol::wire::agent::session::{
    CreateSessionRequest, SessionRosterView, SessionSnapshot, SessionSummary,
};
use wem_protocol::wire::agent::snapshot::{AgentHistoryPageView, TaskOutputResultView};

use wem_protocol::wire::agent::stats::StatsSnapshot;

use crate::daemon_api::{DaemonApi, SessionLoadError, StartChatRequest};

/// DaemonApi 的内存实现（AgentRuntime + 内存库）
pub(crate) struct MemoryDaemon {
    runtime: Arc<SessionRegistry>,
    /// agent.model.list 的返回值：建时取注册表目录的一份，测试可改它模拟 daemon
    /// 热重载后清单变了（注册表的目录在测试里换不了）
    models: std::sync::Mutex<Vec<wem_protocol::wire::agent::model::ModelEntryView>>,
}

impl MemoryDaemon {
    pub(crate) fn new(runtime: Arc<SessionRegistry>) -> Self {
        let models = runtime
            .model_choices()
            .iter()
            .map(super::wire_view::model_entry_view)
            .collect();
        Self {
            runtime,
            models: std::sync::Mutex::new(models),
        }
    }

    /// 模拟 daemon 热重载后的清单变化：下一次 agent.model.list 返回它
    pub(crate) fn set_models(&self, models: Vec<wem_protocol::wire::agent::model::ModelEntryView>) {
        *self.models.lock().unwrap_or_else(|e| e.into_inner()) = models;
    }
}

#[async_trait]
impl DaemonApi for MemoryDaemon {
    async fn server_version(&self) -> Result<String, String> {
        Ok("memory".into())
    }

    async fn server_protocol_version(&self) -> Result<u32, String> {
        Ok(wem_protocol::wire::jsonrpc::PROTOCOL_VERSION)
    }

    /// 内存替身不读写配置文件：读了给空对象，写了当成功
    async fn read_agent_settings(&self) -> Result<serde_json::Value, String> {
        Ok(serde_json::json!({}))
    }

    async fn write_agent_settings(&self, _agent: &serde_json::Value) -> Result<(), String> {
        Ok(())
    }

    async fn list_provider_models(
        &self,
        _provider: &serde_json::Value,
    ) -> Result<Vec<String>, String> {
        Ok(Vec::new())
    }

    async fn mcp_failures(&self) -> Result<std::collections::HashMap<String, String>, String> {
        Ok(std::collections::HashMap::new())
    }

    async fn create_session(&self, opts: Option<CreateSessionRequest>) -> Result<String, String> {
        let config = opts
            .map(super::wire_view::agent_config_from_request)
            .unwrap_or_default();
        self.runtime.create_session(config)
    }

    async fn start_chat(&self, session_id: &str, request: StartChatRequest) -> Result<(), String> {
        self.runtime
            .start_chat_stream(
                session_id,
                request.message,
                Some(request.request_id),
                Some(super::wire_view::delivery_timing(request.delivery)),
                request.attachments,
            )
            .await
            .map_err(|e| format!("{e:?}"))
    }

    async fn send_to_sub_agent(
        &self,
        session_id: &str,
        agent_id: &str,
        message: &str,
    ) -> Result<(), String> {
        self.runtime
            .send_to_sub_agent(session_id, agent_id, message)
            .await
    }

    async fn resolve_permission(
        &self,
        session_id: &str,
        approval_id: &str,
        decision: &ApprovalDecisionView,
    ) -> Result<(), String> {
        self.runtime
            .resolve_permission(
                session_id,
                approval_id,
                super::wire_view::approval_decision(decision.clone()),
            )
            .await
            .map_err(|e| format!("{e:?}"))
    }

    async fn resolve_question(
        &self,
        session_id: &str,
        reply: wem_protocol::wire::agent::event::QuestionReplyView,
    ) -> Result<(), String> {
        self.runtime
            .resolve_question(session_id, question_reply(&reply))
            .await
            .map_err(|e| format!("{e:?}"))
    }

    async fn list_rewind_points(&self, session_id: &str) -> Result<Vec<RewindPointView>, String> {
        Ok(self
            .runtime
            .list_rewind_points(session_id)
            .await?
            .iter()
            .map(super::wire_view::rewind_point_view)
            .collect())
    }

    async fn rewind_conversation(
        &self,
        session_id: &str,
        point_id: &str,
        reason: &str,
    ) -> Result<(), String> {
        self.runtime
            .rewind_conversation(session_id, point_id, reason)
            .await
    }

    async fn search_history(&self, session_id: &str, query: &str) -> Result<Vec<String>, String> {
        self.runtime
            .search_history(session_id, query, 30)
            .await
            .ok_or_else(|| "会话不存在".to_string())
    }

    async fn terminate_task(&self, session_id: &str, task_id: &str) -> Result<bool, String> {
        self.runtime.terminate_task(session_id, task_id).await
    }

    fn set_focus(&self, _session_id: &str) {
        // 内存替身单会话直连，无广播过滤——空操作
    }

    fn clear_focus(&self) {
        // 内存替身没有连接级过滤
    }

    fn subscribe_events(&self) -> broadcast::Receiver<AgentEvent> {
        // 替身不接实时流：测试驱动事件一律直接喂 handle_agent_event——
        // 这条常驻通道恒不投递
        let (tx, rx) = broadcast::channel(1);
        drop(tx);
        rx
    }

    async fn clear_session(&self, session_id: &str) -> Result<(), String> {
        self.runtime.clear_conversation(session_id).await
    }

    async fn dequeue_input(&self, session_id: &str, id: &str) -> Result<String, String> {
        self.runtime.dequeue_input(session_id, id).await
    }

    async fn task_output(
        &self,
        session_id: &str,
        task_id: &str,
        offset: Option<usize>,
    ) -> Result<TaskOutputResultView, String> {
        self.runtime
            .read_task_output(session_id, task_id, offset)
            .await
            .map(|output| super::wire_view::task_output_view(output.as_deref()))
    }

    async fn destroy_session(&self, session_id: &str) -> Result<(), String> {
        self.runtime.destroy_session(session_id).await;
        Ok(())
    }

    async fn abort_session(&self, session_id: &str) -> Result<(), String> {
        self.runtime.abort_session(session_id).await
    }

    async fn list_models(
        &self,
    ) -> Result<Vec<wem_protocol::wire::agent::model::ModelEntryView>, String> {
        Ok(self
            .models
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone())
    }

    async fn list_session_summaries(
        &self,
        folder: Option<&str>,
    ) -> Result<Vec<SessionSummary>, String> {
        self.runtime
            .list_session_summaries(folder)
            .map(|summaries| {
                summaries
                    .iter()
                    .map(super::wire_view::session_summary_view)
                    .collect()
            })
    }

    async fn subscribe_session(
        &self,
        session_id: &str,
    ) -> Result<SessionSnapshot, SessionLoadError> {
        let view =
            self.runtime
                .session_snapshot(session_id)
                .await
                .map_err(|error| match error {
                    wem_agent::agent::sessions::SnapshotError::NotFound(_) => {
                        SessionLoadError::NotFound
                    }
                    other => SessionLoadError::Failed(other.to_string()),
                })?;
        Ok(super::wire_view::session_view(&view))
    }

    async fn agent_history(
        &self,
        session_id: &str,
        agent_id: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<AgentHistoryPageView, String> {
        let page = self
            .runtime
            .agent_history(session_id, agent_id, cursor, limit)
            .await
            .map_err(|e| e.to_string())?;
        Ok(super::wire_view::history_page_view(&page))
    }

    async fn context_snapshot(
        &self,
        session_id: &str,
        agent_id: &str,
    ) -> Result<wem_protocol::wire::agent::context::ContextSnapshot, String> {
        let view = self
            .runtime
            .get_session(session_id)
            .ok_or_else(|| format!("session {session_id} 不存在"))?
            .context_view(agent_id)
            .await?;
        Ok(super::wire_view::context_view(&view, session_id, agent_id))
    }

    async fn update_context(
        &self,
        session_id: &str,
        context: &wem_protocol::wire::agent::context::UserContextView,
    ) -> Result<(), String> {
        self.runtime
            .update_user_context(session_id, super::wire_view::user_context(context.clone()))
            .await
            .map_err(|e| format!("{e:?}"))
    }

    async fn set_session_model(
        &self,
        session_id: &str,
        agent_id: Option<&str>,
        model: &str,
        thinking: Option<wem_protocol::wire::agent::config::ThinkingLevelView>,
    ) -> Result<(), String> {
        // 与 daemon 的 sessions.set_model 同一条规则：模型与档位可以一起给，
        // 但档位不许与 agent_id 同现（档位是会话级的）
        if thinking.is_some() && agent_id.is_some() {
            return Err("thinking 是会话级档位，不能与 agent_id 同时使用".into());
        }
        self.runtime
            .set_session_model(session_id, agent_id, model.to_string())
            .await?;
        if let Some(level) = thinking {
            self.runtime
                .set_session_thinking(session_id, Some(super::wire_view::thinking_level(level)))
                .await?;
        }
        Ok(())
    }

    async fn stats(&self) -> Result<StatsSnapshot, String> {
        Ok(super::wire_view::stats_view(&self.runtime.stats()))
    }

    async fn folder_info(
        &self,
        dir: &str,
    ) -> Result<wem_protocol::wire::folder_info::FolderInfo, String> {
        // 内存替身直接调内核采集（与 daemon 同一份实现，不 mock）
        let path = std::path::PathBuf::from(dir);
        let (name, (git_branch, git_dirty_files)) = tokio::task::spawn_blocking(move || {
            (
                wem_agent::agent::context::probe::folder_name(&path),
                wem_agent::agent::context::probe::git_status(&path),
            )
        })
        .await
        .map_err(|e| e.to_string())?;
        Ok(wem_protocol::wire::folder_info::FolderInfo {
            name,
            git_branch,
            git_dirty_files,
        })
    }

    async fn list_permissions(
        &self,
        session_id: &str,
    ) -> Result<wem_protocol::wire::agent::permission::PermissionSnapshotView, String> {
        Ok(super::wire_view::permission_snapshot_view(
            &self.runtime.list_permissions(session_id).await?,
        ))
    }

    /// 只回答「接受」：真压缩要模型，界面测试里的结果行由测试自己注入事件
    async fn compact(&self, session_id: &str) -> Result<(), String> {
        let _ = session_id;
        Ok(())
    }

    async fn cancel_agent(&self, session_id: &str, agent_id: &str) -> Result<(), String> {
        self.runtime.cancel_sub_agent(session_id, agent_id).await
    }

    fn subscribe_sub_events(&self) -> broadcast::Receiver<(String, AgentEvent)> {
        // 测试替身不接实时子流（子 agent 实时观察走 WS 路径单测）——空通道恒不投递
        let (tx, rx) = broadcast::channel(1);
        drop(tx);
        rx
    }

    fn subscribe_roster(&self) -> broadcast::Receiver<(String, SessionRosterView)> {
        // 测试替身不接 roster 推送（条的数据源走 WS 路径）——空通道恒不投递
        let (tx, rx) = broadcast::channel(1);
        drop(tx);
        rx
    }
}

/// 线上回执 → 内核形状：真实 daemon 在接入层做同一件事
///（wem-daemon 的 api::methods::session::question_reply）。内存替身没有那一层，
/// 就地补一次——这个接口对象一端说线上话，另一端认内核的提问词汇
fn question_reply(
    reply: &wem_protocol::wire::agent::event::QuestionReplyView,
) -> wem_agent::agent::tools::question::QuestionReply {
    use wem_agent::agent::tools::question::{QuestionAnswer, QuestionReply, QuestionResolution};
    use wem_protocol::wire::agent::event::QuestionResolutionView as WireResolution;

    QuestionReply {
        answers: reply
            .answers
            .iter()
            .map(|answer| QuestionAnswer {
                id: answer.id.clone(),
                selected: answer.selected.clone(),
                custom: answer.custom.clone(),
            })
            .collect(),
        resolution: match reply.resolution {
            WireResolution::Answered => QuestionResolution::Answered,
            WireResolution::Auto => QuestionResolution::Auto,
            WireResolution::Dismissed => QuestionResolution::Dismissed,
        },
    }
}
