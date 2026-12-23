//! agent.*：模型清单与统计、模型配置读写、服务商探测、历史与上下文、取消子 agent。

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::Value;

use wem_protocol::wire::ack::Ack;
use wem_protocol::wire::agent::config::{AgentConfigSummary, AgentSectionView};
use wem_protocol::wire::agent::mcp::McpStatus;
use wem_protocol::wire::agent::model::{ModelEntryView, ModelListView, ProviderModelsView};
use wem_protocol::wire::jsonrpc::Id;

use super::secrets::{read_masked_section, restore_api_keys, restore_mcp_secrets};
use crate::api::error::{self, AppError, map_snapshot_error};
use crate::api::wire::connection::WsState;
use crate::api::wire::projection::outbound::{
    context_view, history_page_view, stats_view, thinking_level_config,
};
use crate::api::wire::reply::{self, decode, to_value};
use crate::api::wire::stream::WsSink;

/// 一次回多少条历史：agent.history 与 agent.subscribe 共用的缺省（客户端不传 limit 时）
const DEFAULT_HISTORY_LIMIT: usize = 100;

/// 一页历史的上限：客户端要得再多也按这个截。上限按现有客户端实际要的最大一页定
/// （TUI 的归档加载要 200）；应答带 next_cursor，翻页接着取不受影响
const HISTORY_MAX_LIMIT: usize = 200;

/// 客户端给的历史条数 → 实际取的条数（缺省与越界都落回这个范围）
pub(crate) fn history_limit(limit: Option<usize>) -> usize {
    limit
        .unwrap_or(DEFAULT_HISTORY_LIMIT)
        .clamp(1, HISTORY_MAX_LIMIT)
}

/// 从服务商拉取模型列表的探测参数（表单当前值；key 是打码值或新值）
#[derive(Deserialize)]
struct ProbeProvider {
    id: String,
    protocol: wem_protocol::settings::ModelApiKind,
    base_url: String,
    #[serde(default)]
    api_key: Option<String>,
}

/// 指定会话里的某个成员（agent.cancel 与 agent.context 共用）。子 agent 按 id 或
/// 派发时给的名字寻址
#[derive(Deserialize)]
struct AgentParams {
    session_id: String,
    agent_id: String,
}

/// 表单值 + 已保存基底 → 实际探测用的 EndpointInfo。地址和协议用表单当前值
/// （所见即所测）；key 沿用打码还原语义：*** = 没改动（基底真 key 原样
/// 保留，fetch 时 api_key() 再做环境变量兜底）、空串 = 清除明文、其他 =
/// 新 key；自定义 headers 一律用基底的（表单不管 headers）。
fn resolve_probe_provider(
    form: &ProbeProvider,
    saved: &[wem_protocol::settings::EndpointInfo],
) -> wem_agent::agent::catalog::EndpointInfo {
    let mut info = saved
        .iter()
        .find(|i| i.id == form.id)
        .map(crate::config::translate::endpoint)
        .unwrap_or_else(|| wem_agent::agent::catalog::EndpointInfo::blank(&form.id));
    info.id = form.id.clone();
    info.base_url = form.base_url.clone();
    info.protocol = crate::config::translate::wire_api(form.protocol);
    match form.api_key.as_deref() {
        Some(k) if crate::config::validate::is_masked_key(k) => {}
        Some(k) if !k.is_empty() => info.api_key = Some(k.to_string()),
        _ => info.api_key = None,
    }
    info
}

pub(crate) async fn cancel(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: AgentParams = decode(params)?;
    state
        .daemon
        .session_manager
        .cancel_sub_agent(&p.session_id, &p.agent_id)
        .await
        .map_err(AppError::BadRequest)?;
    to_value(Ack::DONE)
}

pub(crate) async fn context(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: AgentParams = decode(params)?;
    let view = state
        .daemon
        .session_manager
        .agent_context(&p.session_id, &p.agent_id)
        .await
        .ok_or_else(|| AppError::NotFound(format!("session {}", p.session_id)))?
        .map_err(AppError::BadRequest)?;
    to_value(context_view(&view, &p.session_id, &p.agent_id))
}

pub(crate) async fn history(params: &Value, state: &WsState) -> Result<Value, AppError> {
    #[derive(Deserialize)]
    struct HistoryParams {
        session_id: String,
        agent_id: String,
        #[serde(default)]
        cursor: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    }
    let p: HistoryParams = decode(params)?;
    let page = state
        .daemon
        .session_manager
        .agent_history(
            &p.session_id,
            &p.agent_id,
            p.cursor.as_deref(),
            history_limit(p.limit),
        )
        .await
        .map_err(map_snapshot_error)?;
    to_value(history_page_view(&page))
}

pub(crate) fn model_list(state: &WsState) -> Result<Value, AppError> {
    let hub = &state.daemon.session_manager;
    to_value(ModelListView {
        models: hub
            .model_choices()
            .into_iter()
            .map(|choice| ModelEntryView {
                model: choice.model,
                thinking_levels: choice
                    .thinking_levels
                    .into_iter()
                    .map(thinking_level_config)
                    .collect(),
                thinking: thinking_level_config(choice.thinking),
            })
            .collect(),
        model: hub.model_selection(),
    })
}

pub(crate) fn stats(state: &WsState) -> Result<Value, AppError> {
    to_value(stats_view(&state.daemon.session_manager.stats()))
}

/// agent.config.read：模型配置表单数据源。密钥（provider 的 api_key 与 MCP 的
/// env / headers 值）一律打码成 ***尾4，原文不外泄
pub(crate) async fn config_read() -> Result<Value, AppError> {
    to_value(AgentSectionView {
        agent: read_masked_section("agent").await?,
    })
}

/// agent.config.write：表单语义，只覆盖 endpoints / model / max_tokens
/// 与 mcp_servers 四个字段，文件里其余内容（hooks、手写注释等）原样保留。
/// 打码值一律先还原成旧真值（provider 按 id、MCP 按 server 名 + 键名）；
/// mcp_servers 再按接口形状校验（名字、形态、url、头名、env 名），非法输入在落盘
/// 前退回。顺序是先构建 + 应用、再落盘：构建失败时磁盘和运行时都还是旧的，
/// 不会出现「文件已改、内核没换」的分叉；配置错误当场回报给表单
pub(crate) async fn config_write(params: &Value, state: &WsState) -> Result<Value, AppError> {
    #[derive(Deserialize)]
    struct WriteParams {
        agent: Value,
    }
    let p: WriteParams = decode(params)?;
    let daemon = state.daemon.clone();
    // 读全文、构建、写回都是同步文件 IO：挪到阻塞线程，不占 async worker
    let (_, summary) = crate::api::blocking(move || {
        crate::config::commit::edit_section(&daemon, "agent", |old, new| {
            if let Some(endpoints) = p.agent.get("endpoints").cloned() {
                let mut endpoints = endpoints;
                if let Some(arr) = endpoints.as_array_mut() {
                    restore_api_keys(arr, old);
                }
                new["endpoints"] = endpoints;
            }
            if let Some(m) = p.agent.get("model") {
                new["model"] = m.clone();
            }
            if let Some(t) = p.agent.get("max_tokens") {
                new["max_tokens"] = t.clone();
            }
            if let Some(servers) = p.agent.get("mcp_servers") {
                let mut servers = servers.clone();
                restore_mcp_secrets(&mut servers, old)?;
                crate::config::commit::set_mcp_servers(new, &servers)?;
            }
            Ok(())
        })
        .map_err(AppError::BadRequest)
    })
    .await?;
    to_value(AgentConfigSummary {
        ok: true,
        model: summary.model,
        provider_count: summary.provider_count,
    })
}

/// agent.mcp.status：MCP 来源最近一次没连上的原因（键是 server 名，不是来源 id）。
/// 设置界面用它说明「这个源为什么不可用」；source_get 读的是同一份事实，
/// 只是那里按来源 id 列目录
pub(crate) fn mcp_status(state: &WsState) -> Result<Value, AppError> {
    let failures = state
        .daemon
        .session_manager
        .tool_registry()
        .source_failures()
        .into_iter()
        .map(|(source, reason)| (source.local_name().to_string(), reason))
        .collect::<BTreeMap<_, _>>();
    to_value(McpStatus { failures })
}

/// agent.endpoint.models：从服务商拉取模型列表（配置界面的「拉取」按钮）。用表单
/// 当前地址和协议探测（所见即所测），key 的打码值还原成已保存真值。拉取成功 =
/// 地址和 key 都配对了（兼作连接测试），失败人话错误带回表单
///
/// 出网最坏要 45 秒（Anthropic 系最多三个候选地址 × 每个 15 秒）：不等它。解参数
/// 与出网都交给后台任务（参数不合形状也是那一条任务回错），答复带着同一个请求 id
/// 经这条连接的发送队列回来（客户端按 id 配对）；读循环空出来接着收下一条
pub(crate) fn endpoint_models(id: Id, params: &Value, sink: WsSink) {
    let params = params.clone();
    tokio::spawn(async move {
        let response = match probe(params) {
            Ok(info) => match wem_agent::agent::catalog::discovery::fetch_model_list(&info).await {
                Ok(models) => reply::success(id, ProviderModelsView { models }),
                Err(error) => error::to_response(id, AppError::BadRequest(error)),
            },
            Err(error) => error::to_response(id, error),
        };
        reply::send(&sink, response).await;
    });
}

/// 探测要用的那份端点：解表单参数，再与已保存配置合流
fn probe(params: Value) -> Result<wem_agent::agent::catalog::EndpointInfo, AppError> {
    #[derive(Deserialize)]
    struct ProbeParams {
        provider: ProbeProvider,
    }
    let p: ProbeParams = decode(&params)?;
    Ok(resolve_probe_provider(
        &p.provider,
        &crate::config::file::load().agent.endpoints,
    ))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{
        DEFAULT_HISTORY_LIMIT, HISTORY_MAX_LIMIT, ProbeProvider, history, history_limit,
        resolve_probe_provider,
    };
    use serde_json::json;

    use wem_agent::agent::SessionRegistry;
    use wem_agent::agent::catalog::CatalogSnapshot;
    use wem_agent::agent::sessions::SessionSettings;
    use wem_agent::agent::tools::ToolRegistry;

    use crate::api::error::AppError;
    use crate::api::wire::connection::WsState;
    use crate::tests::ws_state_with;

    fn probe(id: &str, key: &str) -> ProbeProvider {
        serde_json::from_value(json!({
            "id": id, "protocol": "responses",
            "base_url": "https://form.example.com", "api_key": key
        }))
        .unwrap()
    }

    /// 历史条数：不传是缺省 100，越界截到 200，过小（含 0）至少取 1
    #[test]
    fn history_limit_defaults_and_caps() {
        assert_eq!(history_limit(None), DEFAULT_HISTORY_LIMIT);
        assert_eq!(history_limit(Some(80)), 80);
        assert_eq!(
            history_limit(Some(HISTORY_MAX_LIMIT + 1)),
            HISTORY_MAX_LIMIT
        );
        assert_eq!(history_limit(Some(0)), 1);
    }

    #[test]
    fn resolve_probe_provider_merges_form_and_saved() {
        // 基底就是配置文件里的那条端点声明（形状归 wem-protocol）
        use wem_protocol::settings::EndpointInfo;
        let saved = vec![EndpointInfo {
            base_url: "https://saved.example.com".into(),
            api_key: Some("sk-real".into()),
            env_key: Some("SOME_KEY".into()),
            ..EndpointInfo::blank("deepseek")
        }];

        // 打码 key（未修改）→ 基底真 key；地址/协议用表单值
        let info = resolve_probe_provider(&probe("deepseek", "***real"), &saved);
        assert_eq!(info.api_key, Some("sk-real".into()));
        assert_eq!(info.env_key, Some("SOME_KEY".into()));
        assert_eq!(info.base_url, "https://form.example.com");

        // 新 key → 明文覆盖（env_key 兜底链保留）
        let info = resolve_probe_provider(&probe("deepseek", "sk-new"), &saved);
        assert_eq!(info.api_key, Some("sk-new".into()));

        // 空串 → 清明文，env_key 兜底仍生效
        let info = resolve_probe_provider(&probe("deepseek", ""), &saved);
        assert_eq!(info.api_key, None);
        assert_eq!(info.env_key, Some("SOME_KEY".into()));

        // 表单里没传 api_key（None）→ 同空串语义
        let mut p = probe("deepseek", "x");
        p.api_key = None;
        let info = resolve_probe_provider(&p, &saved);
        assert_eq!(info.api_key, None);

        // 未保存过的新 provider → 零值基底，key 原样
        let info = resolve_probe_provider(&probe("brand-new", "sk-1"), &saved);
        assert_eq!(info.id, "brand-new");
        assert_eq!(info.api_key, Some("sk-1".into()));
        assert_eq!(info.env_key, None);
    }

    /// 历史页的条数上限：库里 205 条，客户端要 10 万也只回 200 条并给 next_cursor；
    /// 不传 limit 用缺省 100
    #[tokio::test]
    async fn history_pages_are_capped_and_default_to_a_hundred() {
        let home = tempfile::tempdir().unwrap();
        let db = wem_agent::repo::init_memory_db();
        let sessions = Arc::new(SessionRegistry::with_db(
            db.clone(),
            CatalogSnapshot::default(),
            SessionSettings::default(),
            ToolRegistry::new(),
            home.path(),
            &home.path().join("assistant"),
        ));
        let session_id = sessions
            .create_session(wem_agent::agent::config::AgentRecord::default())
            .expect("建会话");
        for i in 0..205 {
            wem_agent::repo::session_repo::append(
                &db,
                "sub-1",
                Some(&session_id),
                &wem_agent::agent::message::AgentMessage::user(format!("第 {i} 条")),
                "2026-01-01T00:00:00Z",
            )
            .expect("追加消息");
        }
        let state: WsState = ws_state_with(home.path(), sessions);

        let capped = history(
            &json!({ "session_id": session_id, "agent_id": "sub-1", "limit": 100_000 }),
            &state,
        )
        .await
        .expect("历史页");
        assert_eq!(
            capped["entries"].as_array().unwrap().len(),
            200,
            "一页最多 200 条"
        );
        assert!(
            capped["next_cursor"].is_string(),
            "被截断的一页要带 next_cursor 接着往前翻"
        );

        let default = history(
            &json!({ "session_id": session_id, "agent_id": "sub-1" }),
            &state,
        )
        .await
        .expect("历史页");
        assert_eq!(
            default["entries"].as_array().unwrap().len(),
            100,
            "不传 limit 用缺省 100"
        );

        let unknown = history(&json!({ "session_id": "s99", "agent_id": "main" }), &state)
            .await
            .expect_err("会话不存在要报错");
        assert!(matches!(unknown, AppError::NotFound(_)), "{unknown}");
    }
}
