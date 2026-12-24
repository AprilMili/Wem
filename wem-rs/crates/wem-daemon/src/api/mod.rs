//! 接入层：解参数、调应用层、把结果和错误翻成线上的形状。业务判断不在这里。
//!
//! 唯一的 method → 处理函数的路由表是本文件的 dispatch：wem_protocol::wire::rpc::methods 的方法名
//! 常量是唯一来源，每个方法名一条臂。没有按前缀猜归属的第二张表。
//!
//! 四个订阅方法在这张表里也各有一条臂：它们要动这条连接自己的转发任务，所以
//! 回包由 stream 直接拼（错误码仍走 api::error）。

mod blocking;
mod error;
mod file;
pub(crate) mod methods;
pub(crate) mod server;
pub(crate) mod wire;

pub(crate) use blocking::blocking;
pub(crate) use error::AppError;
pub use server::ServingDaemon;
pub(crate) use server::run_server;
pub(crate) use wire::connection::{WsState, ws_handler};
pub(crate) use wire::projection::events::spawn_knowledge_broadcaster;
pub(crate) use wire::stream::WsSink;

use wem_protocol::wire::jsonrpc::{Request, Response};
use wem_protocol::wire::rpc::methods as m;

use methods::{
    agent, assets, audio, blocks, documents, folders, fs, info, session, sessions, settings,
    workspaces,
};
use wire::connection::Connection;
use wire::{reply, stream};

/// 一条请求：解参数、调应用层、把结果或错误翻成应答帧。
///
/// 交回 None = 处理函数把答复交给后台任务了：答复带着同一个请求 id 经这条连接的
/// 发送队列回来（客户端按 id 配对），读循环不等它，接着收下一条
pub(crate) async fn dispatch(req: Request, state: &WsState, conn: &Connection) -> Option<Response> {
    let Request {
        id, method, params, ..
    } = req;
    let response = match method.as_str() {
        // ─── 会话生命周期（sessions.*）────────────────────────────
        m::SESSIONS_CREATE => reply::answer(id, sessions::create(&params, state)),
        m::SESSIONS_LIST => reply::answer(id, sessions::list(&params, state)),
        m::SESSIONS_DESTROY => reply::answer(id, sessions::destroy(&params, state).await),
        m::SESSIONS_SET_MODEL => reply::answer(id, sessions::set_model(&params, state).await),
        // ─── 会话内操作（session.*）──────────────────────────────
        m::SESSION_SEND => reply::answer(id, session::send(&params, state, &conn.sink)),
        m::SESSION_SEND_TO_SUB_AGENT => {
            reply::answer(id, session::send_to_sub_agent(&params, state).await)
        }
        m::SESSION_ABORT => reply::answer(id, session::abort(&params, state).await),
        m::SESSION_CLEAR => reply::answer(id, session::clear(&params, state).await),
        m::SESSION_COMPACT => reply::answer(id, session::compact(&params, state).await),
        m::SESSION_DEQUEUE => reply::answer(id, session::dequeue(&params, state).await),
        m::SESSION_PERMISSIONS => reply::answer(id, session::permissions(&params, state).await),
        m::SESSION_RESOLVE_PERMISSION => {
            reply::answer(id, session::resolve_permission(&params, state).await)
        }
        m::SESSION_RESOLVE_QUESTION => {
            reply::answer(id, session::resolve_question(&params, state).await)
        }
        m::SESSION_REWIND_POINTS => reply::answer(id, session::rewind_points(&params, state).await),
        m::SESSION_REWIND_CONVERSATION => {
            reply::answer(id, session::rewind_conversation(&params, state).await)
        }
        m::SESSION_SEARCH => reply::answer(id, session::search(&params, state).await),
        m::SESSION_TASK_OUTPUT => reply::answer(id, session::task_output(&params, state).await),
        m::SESSION_TASK_TERMINATE => {
            reply::answer(id, session::task_terminate(&params, state).await)
        }
        m::SESSION_UPDATE_CONTEXT => {
            reply::answer(id, session::update_context(&params, state).await)
        }
        // ─── 订阅：这条连接自己的转发任务 ─────────────────────────
        m::SESSION_SUBSCRIBE => stream::session_subscribe(id, &params, state, conn).await,
        m::SESSION_UNSUBSCRIBE => stream::session_unsubscribe(id, &params, conn).await,
        m::AGENT_SUBSCRIBE => stream::agent_subscribe(id, &params, state, conn).await,
        m::AGENT_UNSUBSCRIBE => stream::agent_unsubscribe(id, &params, conn).await,
        // ─── agent 级（agent.*）──────────────────────────────────
        m::AGENT_CANCEL => reply::answer(id, agent::cancel(&params, state).await),
        m::AGENT_CONTEXT => reply::answer(id, agent::context(&params, state).await),
        m::AGENT_HISTORY => reply::answer(id, agent::history(&params, state).await),
        m::AGENT_MODEL_LIST => reply::answer(id, agent::model_list(state)),
        m::AGENT_STATS => reply::answer(id, agent::stats(state)),
        m::AGENT_CONFIG_READ => reply::answer(id, agent::config_read().await),
        m::AGENT_CONFIG_WRITE => reply::answer(id, agent::config_write(&params, state).await),
        m::AGENT_ENDPOINT_MODELS => {
            agent::endpoint_models(id, &params, conn.sink.clone());
            return None;
        }
        m::AGENT_MCP_STATUS => reply::answer(id, agent::mcp_status(state)),
        // ─── 知识库（workspaces.* / documents.* / blocks.* / assets.*）──
        m::WORKSPACES_INIT => reply::answer(id, workspaces::init(&params, &state.knowledge).await),
        m::WORKSPACES_OPEN => reply::answer(id, workspaces::open(&params, &state.knowledge).await),
        m::WORKSPACES_LIST => reply::answer(id, workspaces::list(&state.knowledge).await),
        m::WORKSPACES_DISCOVER => {
            reply::answer(id, workspaces::discover(&params, &state.knowledge).await)
        }
        m::WORKSPACES_CLOSE => {
            reply::answer(id, workspaces::close(&params, &state.knowledge).await)
        }
        m::DOCUMENTS_LIST => reply::answer(id, documents::list(&params, &state.knowledge).await),
        m::DOCUMENTS_GET => reply::answer(id, documents::get(&params, &state.knowledge).await),
        m::DOCUMENTS_CREATE => {
            reply::answer(id, documents::create(&params, &state.knowledge).await)
        }
        m::DOCUMENTS_RENAME => {
            reply::answer(id, documents::rename(&params, &state.knowledge).await)
        }
        m::DOCUMENTS_OPEN_FILE => {
            reply::answer(id, documents::open_file(&params, &state.knowledge).await)
        }
        m::DOCUMENTS_SAVE_FILE => {
            reply::answer(id, documents::save_file(&params, &state.knowledge).await)
        }
        m::FOLDERS_CREATE => reply::answer(id, folders::create(&params, &state.knowledge).await),
        m::FOLDERS_DELETE => reply::answer(id, folders::delete(&params, &state.knowledge).await),
        m::BLOCKS_INSERT => reply::answer(id, blocks::insert(&params, &state.knowledge).await),
        m::BLOCKS_INSERT_MANY => {
            reply::answer(id, blocks::insert_many(&params, &state.knowledge).await)
        }
        m::BLOCKS_UPDATE => reply::answer(id, blocks::update(&params, &state.knowledge).await),
        m::BLOCKS_MOVE => reply::answer(id, blocks::r#move(&params, &state.knowledge).await),
        m::BLOCKS_DELETE => reply::answer(id, blocks::delete(&params, &state.knowledge).await),
        m::BLOCKS_SEARCH => reply::answer(id, blocks::search(&params, &state.knowledge).await),
        m::BLOCKS_LOOKUP => reply::answer(id, blocks::lookup(&params, &state.knowledge).await),
        m::BLOCKS_TO_MARKDOWN => reply::answer(id, blocks::to_markdown(&params)),
        m::BLOCKS_FROM_MARKDOWN => reply::answer(id, blocks::from_markdown(&params)),
        m::ASSETS_PUT => reply::answer(id, assets::put(&params, &state.knowledge).await),
        // ─── 设置与语音（settings.* / audio.*）───────────────────
        m::SETTINGS_GET => reply::answer(id, settings::get(&state.settings).await),
        m::SETTINGS_SET => reply::answer(id, settings::set(&params, &state.settings).await),
        m::AUDIO_STATUS => reply::answer(id, audio::status()),
        m::AUDIO_CONFIG_READ => reply::answer(id, audio::config_read().await),
        m::AUDIO_CONFIG_WRITE => {
            reply::answer(id, audio::config_write(&params, &state.daemon).await)
        }
        // ─── 其它（服务与文件夹信息）─────────────────────────────
        m::SERVER_INFO => reply::answer(id, info::server_info()),
        m::FOLDER_INFO => reply::answer(id, info::folder_info(&params).await),
        m::DAEMON_ACTIVITY => reply::answer(id, info::daemon_activity(state)),
        // ─── 文件树（fs.*）───────────────────────────────────────
        m::FS_LIST => reply::answer(id, fs::list(&params).await),
        m::FS_READ => reply::answer(id, fs::read(&params).await),
        m::FS_WRITE => reply::answer(id, fs::write(&params).await),
        m::FS_CREATE => reply::answer(id, fs::create(&params, state).await),
        m::FS_RENAME => reply::answer(id, fs::rename(&params, state).await),
        m::FS_DELETE => reply::answer(id, fs::delete(&params, state).await),
        _ => error::to_response(
            id,
            AppError::MethodNotFound(format!("未知 method: {method}")),
        ),
    };
    Some(response)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};
    use wem_protocol::wire::jsonrpc::{Id, METHOD_NOT_FOUND, Request};

    use super::*;
    use crate::tests::{connection, ws_state};

    /// 协议表里的每个方法名都要路由到处理函数。路由表按字符串 match，编译器看不见
    /// 少了一条臂，漏掉的方法客户端只收到「未知 method」，没有任何编译期信号——
    /// 这条盯「表里有名字、daemon 没路由」。
    /// 参数一律给空对象：每个方法都会走到解参数那一步，交出什么错误都行，
    /// 只有「未知 method」是不允许的。
    #[tokio::test]
    async fn every_protocol_method_reaches_a_handler() {
        let home = tempfile::tempdir().unwrap();
        let state = ws_state(home.path());
        let (conn, _outbox) = connection();

        for method in wem_protocol::wire::rpc::methods::ALL {
            let response =
                dispatch(Request::new(Id::Num(1), method, json!({})), &state, &conn).await;
            if let Some(response) = response {
                assert_ne!(
                    response.error.map(|error| error.code),
                    Some(METHOD_NOT_FOUND),
                    "{method} 没有路由归属"
                );
            }
        }

        let unknown = dispatch(
            Request::new(Id::Num(2), "nonsense.method", json!({})),
            &state,
            &conn,
        )
        .await
        .expect("未知方法当场回错");
        assert_eq!(
            unknown.error.map(|error| error.code),
            Some(METHOD_NOT_FOUND),
            "协议表里没有的方法要明确报出来，不是静默成功"
        );
    }

    /// `agent.endpoint.models` 把答复交给后台：dispatch 当场交回 None，答复带着
    /// 同一个请求 id 走这条连接的发送队列回来（参数不合形状也走同一条路）
    #[tokio::test]
    async fn a_deferred_answer_comes_back_through_the_outbox_with_the_request_id() {
        let home = tempfile::tempdir().unwrap();
        let state = ws_state(home.path());
        let (conn, mut outbox) = connection();

        let routed = dispatch(
            Request::new(Id::Num(41), m::AGENT_ENDPOINT_MODELS, json!({})),
            &state,
            &conn,
        )
        .await;
        assert!(routed.is_none(), "出网探测不等：这条请求没有当场答复");

        let frame = tokio::time::timeout(std::time::Duration::from_secs(2), outbox.recv())
            .await
            .expect("答复应很快回来")
            .expect("连接还在");
        let axum::extract::ws::Message::Text(text) = frame else {
            panic!("应为文本帧");
        };
        let value: Value = serde_json::from_str(text.as_str()).expect("JSON 帧");
        assert_eq!(value["id"], 41, "答复带着同一个请求 id 回来");
        assert_eq!(
            value["error"]["code"],
            wem_protocol::wire::jsonrpc::INVALID_PARAMS,
            "参数不合形状也在同一条后台任务里回错: {value}"
        );
    }
}
