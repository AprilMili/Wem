//! 订阅方法：session/agent 的 subscribe 与 unsubscribe，以及它们操作的那张订阅表。

use std::collections::HashMap;

use serde_json::Value;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use wem_protocol::wire::ack::UnsubscribeAck;
use wem_protocol::wire::jsonrpc::{Id, Response};

use super::forward::{forward_agent_events, forward_session_metadata};
use super::watermark::resume_or_snapshot;
use crate::api::error::{AppError, map_snapshot_error, to_response};
use crate::api::wire::connection::{Connection, WsState};
use crate::api::wire::projection::outbound::{agent_view, session_view};
use crate::api::wire::reply;

// ─── 订阅表 ─────────────────────────────────────────────────────

/// 一条连接持有的订阅：键 → 终止令牌。一条连接可以同时持有多条订阅，
/// 同一把键上新的替换旧的，取消按键找。
pub(crate) struct ConnectionSubscriptions {
    entries: Mutex<HashMap<String, CancellationToken>>,
}

impl ConnectionSubscriptions {
    pub(crate) fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
        }
    }

    async fn replace(&self, key: String, token: CancellationToken) {
        let mut entries = self.entries.lock().await;
        if let Some(old) = entries.insert(key, token) {
            old.cancel();
        }
    }

    async fn cancel(&self, key: &str) -> bool {
        let token = self.entries.lock().await.remove(key);
        if let Some(token) = token {
            token.cancel();
            true
        } else {
            false
        }
    }
}

// ─── 订阅方法 ─────────────────────────────────────────────────────

/// 一个必填的非空字符串参数：缺了或空串都算没给
fn required<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
}

/// 会话元数据转发在订阅表里的键（退订按同一个键找）
fn session_key(session_id: &str) -> String {
    format!("session:{session_id}")
}

/// 单个 agent 事件转发在订阅表里的键。与元数据那条分开记：退掉一个不动另一个
fn agent_key(session_id: &str, agent_id: &str) -> String {
    format!("agent:{session_id}:{agent_id}")
}

/// session.subscribe：会话全景快照，加主 Agent 事件与会话元数据两条转发。
pub(crate) async fn session_subscribe(
    id: Id,
    params: &Value,
    state: &WsState,
    conn: &Connection,
) -> Response {
    let Some(session_id) = required(params, "session_id") else {
        return to_response(
            id,
            AppError::BadRequest("session.subscribe 需要 session_id".to_string()),
        );
    };
    // 先订阅、再取快照。反过来的话，两步之间产生的事件既不在快照里、
    // 也没人接住，永久丢失（界面停在半截消息）。订阅先到手后，快照之前
    // 的事件先堆在接收端，随后按快照水位去重。
    let Some(metadata) = state
        .daemon
        .session_manager
        .subscribe_session_metadata(session_id)
        .await
    else {
        return to_response(id, AppError::NotFound(format!("session {session_id}")));
    };
    let Some(events) = state
        .daemon
        .session_manager
        .subscribe_agent_events(session_id, wem_agent::agent::sessions::MAIN_AGENT_ID)
        .await
    else {
        return to_response(
            id,
            AppError::NotFound(format!("session {session_id} 的主 Agent")),
        );
    };
    let view = match state
        .daemon
        .session_manager
        .session_snapshot(session_id)
        .await
    {
        Ok(snapshot) => snapshot,
        Err(e) => return to_response(id, map_snapshot_error(e)),
    };
    let (watermark, replay, resumed) = resume_or_snapshot(
        &state.daemon.session_manager,
        session_id,
        wem_agent::agent::sessions::MAIN_AGENT_ID,
        params.get("since"),
        &view.main_agent.stream_epoch,
        view.main_agent.last_seq,
    )
    .await;
    let mut snapshot = session_view(&view);
    snapshot.main_agent.resumed_from = resumed;
    // 两路订阅各持一个令牌：session.subscribe 同时开「元数据」与
    // 「主 Agent 事件」两条转发。若共用一个令牌，后续
    // agent.subscribe 替换 agent:<sid>:main 键时会 cancel 掉它，
    // 把元数据转发一并杀掉（协议允许一条连接同时持有多个订阅）
    let metadata_token = conn.closed.child_token();
    let events_token = conn.closed.child_token();
    conn.subscriptions
        .replace(session_key(session_id), metadata_token.clone())
        .await;
    conn.subscriptions
        .replace(
            agent_key(session_id, wem_agent::agent::sessions::MAIN_AGENT_ID),
            events_token.clone(),
        )
        .await;
    tokio::spawn(forward_session_metadata(
        metadata,
        state.daemon.session_manager.clone(),
        session_id.to_string(),
        conn.sink.clone(),
        metadata_token,
    ));
    tokio::spawn(forward_agent_events(
        events,
        watermark,
        replay,
        state.daemon.session_manager.clone(),
        session_id.to_string(),
        wem_agent::agent::sessions::MAIN_AGENT_ID.to_string(),
        conn.sink.clone(),
        events_token,
    ));
    reply::success(id, snapshot)
}

/// session.unsubscribe：停掉这个会话的两条转发。
pub(crate) async fn session_unsubscribe(id: Id, params: &Value, conn: &Connection) -> Response {
    let Some(session_id) = required(params, "session_id") else {
        return to_response(
            id,
            AppError::BadRequest("session.unsubscribe 需要 session_id".to_string()),
        );
    };
    let cancelled = conn.subscriptions.cancel(&session_key(session_id)).await;
    let agent_cancelled = conn
        .subscriptions
        .cancel(&agent_key(
            session_id,
            wem_agent::agent::sessions::MAIN_AGENT_ID,
        ))
        .await;
    reply::success(
        id,
        UnsubscribeAck {
            ok: true,
            cancelled: cancelled || agent_cancelled,
        },
    )
}

/// agent.subscribe：单个成员的事件流和它的快照。
pub(crate) async fn agent_subscribe(
    id: Id,
    params: &Value,
    state: &WsState,
    conn: &Connection,
) -> Response {
    let session_id = required(params, "session_id");
    let agent_id = required(params, "agent_id");
    let (Some(session_id), Some(agent_id)) = (session_id, agent_id) else {
        return to_response(
            id,
            AppError::BadRequest("agent.subscribe 需要 session_id 和 agent_id".to_string()),
        );
    };
    // 先订阅、再取快照（同 session.subscribe：窗口内的事件不能丢）
    let Some(events) = state
        .daemon
        .session_manager
        .subscribe_agent_events(session_id, agent_id)
        .await
    else {
        return to_response(id, AppError::NotFound(format!("agent {agent_id}")));
    };
    let view = match state
        .daemon
        .session_manager
        .agent_snapshot(
            session_id,
            agent_id,
            params.get("cursor").and_then(Value::as_str),
            crate::api::methods::agent::history_limit(
                params
                    .get("limit")
                    .and_then(Value::as_u64)
                    .map(|value| value as usize),
            ),
        )
        .await
    {
        Ok(snapshot) => snapshot,
        Err(e) => return to_response(id, map_snapshot_error(e)),
    };
    let (watermark, replay, resumed) = resume_or_snapshot(
        &state.daemon.session_manager,
        session_id,
        agent_id,
        params.get("since"),
        &view.stream_epoch,
        view.last_seq,
    )
    .await;
    let mut snapshot = agent_view(&view);
    snapshot.resumed_from = resumed;
    let token = conn.closed.child_token();
    let key = agent_key(session_id, agent_id);
    conn.subscriptions.replace(key, token.clone()).await;
    tokio::spawn(forward_agent_events(
        events,
        watermark,
        replay,
        state.daemon.session_manager.clone(),
        session_id.to_string(),
        agent_id.to_string(),
        conn.sink.clone(),
        token,
    ));
    reply::success(id, snapshot)
}

/// agent.unsubscribe：停掉单个成员的转发。
pub(crate) async fn agent_unsubscribe(id: Id, params: &Value, conn: &Connection) -> Response {
    let session_id = required(params, "session_id");
    let agent_id = required(params, "agent_id");
    let (Some(session_id), Some(agent_id)) = (session_id, agent_id) else {
        return to_response(
            id,
            AppError::BadRequest("agent.unsubscribe 需要 session_id 和 agent_id".to_string()),
        );
    };
    let cancelled = conn
        .subscriptions
        .cancel(&agent_key(session_id, agent_id))
        .await;
    reply::success(
        id,
        UnsubscribeAck {
            ok: true,
            cancelled,
        },
    )
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;
    use tokio_util::sync::CancellationToken;
    use wem_agent::agent::events::AgentUpdate;

    use super::super::forward::forward_agent_events;
    use super::super::watermark::SnapshotWatermark;
    use super::{ConnectionSubscriptions, agent_key};
    use crate::tests::hub_with_db;

    /// 退订停的是订阅表里那把令牌：cancel 之后转发任务退出，这条连接订过的事件
    /// 再来也不投递——订阅归连接、不随视图释放，客户端退订就得真的停
    #[tokio::test]
    async fn unsubscribed_forward_stops_delivering() {
        let data_root = tempfile::tempdir().expect("系统临时目录不可用");
        let sessions = hub_with_db(data_root.path());
        let id = sessions
            .create_session(wem_agent::agent::config::AgentRecord::default())
            .expect("建会话");
        let events = sessions
            .subscribe_agent_events(&id, "main")
            .await
            .expect("订阅主 agent");
        let stream = sessions.get_event_sender(&id).expect("事件流");
        let (sink, mut outbox) = mpsc::channel(8);
        let subscriptions = ConnectionSubscriptions::new();
        let token = CancellationToken::new();
        let key = agent_key(&id, "main");
        subscriptions.replace(key.clone(), token.clone()).await;
        let task = tokio::spawn(forward_agent_events(
            events,
            SnapshotWatermark::new(stream.epoch().to_string(), stream.last_seq()),
            Vec::new(),
            sessions.clone(),
            id.clone(),
            "main".into(),
            sink,
            token,
        ));

        assert!(subscriptions.cancel(&key).await, "退订要找到并停掉那条转发");
        tokio::time::timeout(std::time::Duration::from_secs(2), task)
            .await
            .expect("退订后转发任务应退出")
            .expect("任务不 panic");
        stream.send(AgentUpdate::TextDelta {
            text: "退订之后".into(),
        });
        assert!(
            outbox.try_recv().is_err(),
            "退订之后的事件不该再送达这条连接"
        );
        assert!(
            !subscriptions.cancel(&key).await,
            "退过的再退一次：本来就没了"
        );
    }
}
