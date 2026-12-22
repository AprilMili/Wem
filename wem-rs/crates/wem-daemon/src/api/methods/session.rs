//! session.*：会话内的操作——聊天、审批与提问、回退、任务、检索、上下文。

use serde::Deserialize;
use serde_json::Value;

use wem_agent::agent::sessions::types::{
    ResolvePermissionError, ResolveQuestionError, UpdateContextError,
};
use wem_protocol::wire::ack::Ack;
use wem_protocol::wire::agent::context::UserContextView;
use wem_protocol::wire::agent::permission::ApprovalDecisionView;
use wem_protocol::wire::agent::run::DequeuedInputView;
use wem_protocol::wire::agent::session::SessionSearchView;
use wem_protocol::wire::agent::snapshot::TaskStoppedView;

use crate::api::error::AppError;
use crate::api::wire::connection::WsState;
use crate::api::wire::projection::inbound;
use crate::api::wire::projection::outbound::{
    permission_snapshot_view, rewind_point_view, task_output_view,
};
use crate::api::wire::reply::{decode, to_value};
use crate::api::wire::stream::{WsSink, push_chat};

/// 只带会话 id 的参数（session.* 与 sessions.* 共用）
#[derive(Deserialize)]
pub(crate) struct SessionIdParams {
    pub(crate) session_id: String,
}

#[derive(Deserialize)]
struct ChatParams {
    session_id: String,
    message: String,
    request_id: Option<String>,
    /// 忙时投递模式（缺省 follow_up）；空闲时忽略
    #[serde(default)]
    delivery: Option<wem_protocol::wire::agent::run::DeliveryMode>,
    /// 图片附件路径（多模态输入；daemon 物化进会话数据目录）
    #[serde(default)]
    attachments: Vec<String>,
}

/// 发给指定子 agent（TUI 观察子 agent 时的输入；agent_id 可传 id 或名字）
#[derive(Deserialize)]
struct SendToSubAgentParams {
    session_id: String,
    agent_id: String,
    message: String,
}

#[derive(Deserialize)]
struct ResolvePermissionParams {
    session_id: String,
    /// PermissionRequired 事件里的全局唯一审批 id
    approval_id: String,
    decision: ApprovalDecisionView,
}

#[derive(Deserialize)]
struct ResolveQuestionParams {
    session_id: String,
    /// 提问回执：每问的答案（按 id 映射：选中索引 + 「其它」自由文本）
    /// 加上结束原因（用户作答 / 超时自动继续 / 用户放弃）
    reply: wem_protocol::wire::agent::event::QuestionReplyView,
}

#[derive(Deserialize)]
struct RewindConversationParams {
    session_id: String,
    /// session.rewind_points 返回的 opaque id
    point_id: String,
    #[serde(default)]
    reason: Option<String>,
}

/// 撤回排队输入（Alt+↑ 取回编辑）
#[derive(Deserialize)]
struct DequeueParams {
    session_id: String,
    /// 入队事件（InputQueued）的 id
    id: String,
}

#[derive(Deserialize)]
struct TaskIdParams {
    session_id: String,
    /// 任务登记 id（roster 的 tasks 或 task_list 里的 id）
    task_id: String,
    /// 输出读取起点（字符偏移；None = 从头，首拉用）
    #[serde(default)]
    offset: Option<usize>,
}

#[derive(Deserialize)]
struct SearchParams {
    session_id: String,
    query: String,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct UpdateContextParams {
    session_id: String,
    context: UserContextView,
}

/// session.send：启动一轮对话。成功即返回，事件经这条连接的转发任务推送；
/// 启动失败（忙、重复请求等）走 agent.error 通知回发起方
pub(crate) fn send(params: &Value, state: &WsState, sink: &WsSink) -> Result<Value, AppError> {
    let p: ChatParams = decode(params)?;
    let hub = state.daemon.session_manager.clone();
    let sink = sink.clone();
    tokio::spawn(async move {
        push_chat(
            hub,
            &p.session_id,
            p.message,
            p.request_id,
            inbound::delivery_timing(p.delivery),
            p.attachments,
            sink,
        )
        .await;
    });
    to_value(Ack::DONE)
}

/// session.send_to_sub_agent：发给指定子 agent（与模型侧 send_to_sub_agent 同一落地路径）
pub(crate) async fn send_to_sub_agent(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: SendToSubAgentParams = decode(params)?;
    state
        .daemon
        .session_manager
        .send_to_sub_agent(&p.session_id, &p.agent_id, &p.message)
        .await
        .map_err(AppError::BadRequest)?;
    to_value(Ack::DONE)
}

pub(crate) async fn abort(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: SessionIdParams = decode(params)?;
    state
        .daemon
        .session_manager
        .abort_session(&p.session_id)
        .await
        // 中止只失败在两件事上：会话没有装载的活现场、或者正在关闭。都是「这一轮
        // 现在没有可中止的」，不是这台机器出了故障
        .map_err(AppError::BadRequest)?;
    to_value(Ack::DONE)
}

/// session.clear：清空会话（写 Cleared 边界，历史仍可回退）
pub(crate) async fn clear(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: SessionIdParams = decode(params)?;
    state
        .daemon
        .session_manager
        .clear_conversation(&p.session_id)
        .await
        .map_err(AppError::BadRequest)?;
    to_value(Ack::DONE)
}

/// session.compact：手动压缩（与自动压缩同一条管线）。答复只表示接受或拒绝，
/// 结果经 agent.event 送达（成功 system_notice，失败 error）
pub(crate) async fn compact(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: SessionIdParams = decode(params)?;
    state
        .daemon
        .session_manager
        .force_compact(&p.session_id)
        .await
        .map_err(AppError::BadRequest)?;
    to_value(Ack::DONE)
}

pub(crate) async fn dequeue(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: DequeueParams = decode(params)?;
    let text = state
        .daemon
        .session_manager
        .dequeue_input(&p.session_id, &p.id)
        .await
        .map_err(AppError::BadRequest)?;
    to_value(DequeuedInputView { text })
}

/// session.permissions：权限快照（规则 deny 组在前、组内按来源优先级 + bypass 开关）
pub(crate) async fn permissions(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: SessionIdParams = decode(params)?;
    let snapshot = state
        .daemon
        .session_manager
        .list_permissions(&p.session_id)
        .await
        .map_err(AppError::BadRequest)?;
    to_value(permission_snapshot_view(&snapshot))
}

/// session.resolve_permission：回执一次审批
pub(crate) async fn resolve_permission(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: ResolvePermissionParams = decode(params)?;
    state
        .daemon
        .session_manager
        .resolve_permission(
            &p.session_id,
            &p.approval_id,
            inbound::approval_decision(p.decision),
        )
        .await
        // 三种失败都是「这次点的审批已经过去了」：会话不在内存、没有这一条挂起槽、
        // 等待端已经关掉。客户端重取快照之后照常用，不是服务器故障
        .map_err(|error| match error {
            ResolvePermissionError::SessionNotFound => {
                AppError::NotFound(format!("session {}", p.session_id))
            }
            ResolvePermissionError::NoPendingApproval => AppError::BadRequest(format!(
                "没有待处理的审批：{}（可能已处理或属于别的会话）",
                p.approval_id
            )),
            ResolvePermissionError::ApprovalChannelClosed => AppError::BadRequest(format!(
                "审批 {} 的等待端已关闭（这一轮已经结束）",
                p.approval_id
            )),
        })?;
    to_value(Ack::DONE)
}

/// session.resolve_question：回执一次提问
pub(crate) async fn resolve_question(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: ResolveQuestionParams = decode(params)?;
    state
        .daemon
        .session_manager
        .resolve_question(&p.session_id, question_reply(&p.reply))
        .await
        // 同审批：会话不在内存、没有挂起的提问、等待端已关，都是这次回执来晚了
        .map_err(|error| match error {
            ResolveQuestionError::SessionNotFound => {
                AppError::NotFound(format!("session {}", p.session_id))
            }
            ResolveQuestionError::NoPendingQuestion => {
                AppError::BadRequest("没有等待中的提问（可能已超时或被别处答过）".to_string())
            }
            ResolveQuestionError::QuestionChannelClosed => {
                AppError::BadRequest("提问的等待端已关闭（这一轮已经结束）".to_string())
            }
        })?;
    to_value(Ack::DONE)
}

/// 回执的内核形状：答案与结束原因逐档翻（内核那一份是 ask_user 的词汇）。
/// 线上叫法不进内核——边界的参数翻译只在这一处发生
fn question_reply(
    reply: &wem_protocol::wire::agent::event::QuestionReplyView,
) -> wem_agent::agent::tools::question::QuestionReply {
    use wem_agent::agent::tools::question::QuestionResolution;
    use wem_protocol::wire::agent::event::QuestionResolutionView as WireResolution;

    wem_agent::agent::tools::question::QuestionReply {
        answers: reply
            .answers
            .iter()
            .map(|answer| wem_agent::agent::tools::question::QuestionAnswer {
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

/// session.rewind_points：统一回退点列表（有效消息边界 + 可绑定的编辑快照）
pub(crate) async fn rewind_points(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: SessionIdParams = decode(params)?;
    let points = state
        .daemon
        .session_manager
        .list_rewind_points(&p.session_id)
        .await
        .map_err(AppError::BadRequest)?;
    to_value(wem_protocol::wire::agent::rewind::RewindPointsResponse {
        points: points.iter().map(rewind_point_view).collect(),
    })
}

/// session.rewind_conversation：对话回退；快照点存在时同一事务序列里恢复文件
pub(crate) async fn rewind_conversation(
    params: &Value,
    state: &WsState,
) -> Result<Value, AppError> {
    let p: RewindConversationParams = decode(params)?;
    state
        .daemon
        .session_manager
        .rewind_conversation(
            &p.session_id,
            &p.point_id,
            p.reason.as_deref().unwrap_or("user rewind"),
        )
        .await
        .map_err(AppError::BadRequest)?;
    to_value(Ack::DONE)
}

pub(crate) async fn search(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: SearchParams = decode(params)?;
    let hits = state
        .daemon
        .session_manager
        .search_history(&p.session_id, &p.query, p.limit.unwrap_or(30))
        .await
        .ok_or_else(|| AppError::NotFound("会话不存在".to_string()))?;
    to_value(SessionSearchView { hits })
}

/// session.task_output：读长任务输出（/agents 面板；与模型侧 task_output 同一入口）
pub(crate) async fn task_output(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: TaskIdParams = decode(params)?;
    let output = state
        .daemon
        .session_manager
        .read_task_output(&p.session_id, &p.task_id, p.offset)
        .await
        .map_err(AppError::BadRequest)?;
    to_value(task_output_view(output.as_deref()))
}

/// session.task_terminate：终止长任务（/agents 面板；与模型侧 task_terminate 同一入口）
pub(crate) async fn task_terminate(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: TaskIdParams = decode(params)?;
    let stopped = state
        .daemon
        .session_manager
        .terminate_task(&p.session_id, &p.task_id)
        .await
        .map_err(AppError::BadRequest)?;
    to_value(TaskStoppedView { stopped })
}

/// session.update_context：更新用户上下文
pub(crate) async fn update_context(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: UpdateContextParams = decode(params)?;
    state
        .daemon
        .session_manager
        .update_user_context(&p.session_id, inbound::user_context(p.context))
        .await
        .map_err(|error| match error {
            UpdateContextError::SessionNotFound => {
                AppError::NotFound(format!("session {}", p.session_id))
            }
            UpdateContextError::SessionClosing => {
                AppError::BadRequest("会话正在关闭，上下文没有更新".to_string())
            }
        })?;
    to_value(Ack::DONE)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;

    use dashmap::DashMap;
    use serde_json::json;

    use wem_agent::agent::SessionRegistry;
    use wem_agent::agent::tools::{McpRegistry, ToolRegistry};

    use super::*;
    use crate::config::settings::SettingsState;
    use crate::knowledge::Knowledge;

    /// 空内核 + 空知识库 + 临时数据目录：只为把回执一路跑到会话层
    async fn state_in(home: &std::path::Path) -> WsState {
        WsState {
            daemon: Arc::new(crate::DaemonState {
                session_manager: Arc::new(SessionRegistry::new(home, home)),
                mcp_align: crate::mcp_align::McpAligner::spawn(
                    Arc::new(McpRegistry::new()),
                    Arc::new(ToolRegistry::new()),
                ),
            }),
            knowledge: Knowledge::load(&home.join("workspaces.json")),
            connections: Arc::new(DashMap::new()),
            next_conn_id: Arc::new(AtomicUsize::new(0)),
            settings: SettingsState {
                data_dir: home.to_path_buf(),
            },
        }
    }

    /// 审批、提问、上下文三条回执的失败都是「这次来晚了」：会话不在就是找不到，
    /// 挂起槽不在就是参数错——都不能报成服务器内部故障
    #[tokio::test]
    async fn late_receipts_are_not_reported_as_internal_errors() {
        let home = tempfile::tempdir().unwrap();
        let state = state_in(home.path()).await;

        let permission = resolve_permission(
            &json!({
                "session_id": "s99",
                "approval_id": "a1",
                "decision": { "action": "allow_once" },
            }),
            &state,
        )
        .await
        .unwrap_err();
        assert!(matches!(permission, AppError::NotFound(_)), "{permission}");
        let question = resolve_question(
            &json!({ "session_id": "s99", "reply": { "answers": [] } }),
            &state,
        )
        .await
        .unwrap_err();
        assert!(matches!(question, AppError::NotFound(_)), "{question}");
        let context = update_context(&json!({ "session_id": "s99", "context": {} }), &state)
            .await
            .unwrap_err();
        assert!(matches!(context, AppError::NotFound(_)), "{context}");

        // 会话在、只是没有挂起项：审批 ID 对不上就是参数错
        let session_id = state
            .daemon
            .session_manager
            .create_session(wem_agent::agent::config::AgentConfig::default())
            .expect("建会话");
        let stale_approval = resolve_permission(
            &json!({
                "session_id": session_id,
                "approval_id": "a1",
                "decision": { "action": "deny" },
            }),
            &state,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(stale_approval, AppError::BadRequest(_)),
            "{stale_approval}"
        );
        let stale_question = resolve_question(
            &json!({ "session_id": session_id, "reply": { "answers": [] } }),
            &state,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(stale_question, AppError::BadRequest(_)),
            "{stale_question}"
        );
    }
}
