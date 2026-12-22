//! 模型发现 — 调 provider 的「模型列表」接口拉取可用模型（GET /models）
//!
//! 配置界面的「从服务商拉取」背后是一次这个调用；拉取成功同时说明地址和
//! key 都配对了（兼作连接测试），失败把人话错误带回表单。
//! 列表端点返回 {"data":[{"id":...}]}；Chat/Responses 是 GET {base_url}/models
//! 配 Bearer，Anthropic 兼容端点有几种地址形态，候选列表见 anthropic_candidates。

use std::collections::HashMap;
use std::time::Duration;

use wem_agent_core::model::ModelApiKind;

use super::declaration::EndpointInfo;

/// 模型列表端点：{base_url}/models（与各协议消息端点同一路径工作空间，
/// base_url 写到 /v1 就是 /v1/models）
fn models_url(base_url: &str) -> String {
    format!("{}/models", base_url.trim_end_matches('/'))
}

/// 候选端点用哪套认证头
#[derive(Clone, Copy, Debug, PartialEq)]
enum ListAuth {
    /// 跟随消息端点：Chat/Responses 用 Bearer，Anthropic 用 x-api-key + version
    Protocol,
    /// OpenAI 兼容面的 Bearer（同一个 key）
    Bearer,
}

/// 站点根（scheme://host[:port]）：Anthropic 兼容端点的 base_url 常带协议路径
///（…/anthropic、…/v1），列表接口却可能在根路径的 OpenAI 兼容面上
fn origin_of(base_url: &str) -> Option<String> {
    let (scheme, rest) = base_url.split_once("://")?;
    let host = rest.split('/').next()?;
    if host.is_empty() {
        return None;
    }
    Some(format!("{scheme}://{host}"))
}

/// Anthropic 协议的模型列表候选端点（依次尝试，取第一个 2xx）。
/// Anthropic 兼容端点的 base_url 有几种写法，列表接口不一定在协议路径下：
/// - 带 /v1（官方形态 https://api.anthropic.com/v1）→ {base}/models
/// - 不带 /v1（智谱兼容形态 https://.../anthropic）→ {base}/models 与
///   {base}/v1/models（智谱的模型列表端点只认带 v1 的——不带 v1 返回
///   {"code":500,"msg":"404"} 空壳）
/// - 以上都没有时试同一 host 根路径的 {origin}/models（DeepSeek 的 anthropic
///   路径没有列表接口，根路径的 OpenAI 兼容面有），那条用 Bearer 认证
fn anthropic_candidates(base_url: &str) -> Vec<(String, ListAuth)> {
    let base = base_url.trim_end_matches('/');
    let mut candidates = vec![(format!("{base}/models"), ListAuth::Protocol)];
    if !base.ends_with("/v1") {
        candidates.push((format!("{base}/v1/models"), ListAuth::Protocol));
        if let Some(origin) = origin_of(base) {
            candidates.push((format!("{origin}/models"), ListAuth::Bearer));
        }
    }
    candidates
}

fn candidates_of(info: &EndpointInfo) -> Vec<(String, ListAuth)> {
    match info.protocol {
        ModelApiKind::AnthropicMessages => anthropic_candidates(&info.base_url),
        _ => vec![(models_url(&info.base_url), ListAuth::Protocol)],
    }
}

/// 非 2xx 响应的人话错误。401/403 说明 key 配错了（不会自己好），补一句
/// 怎么修（与 types.rs 的 api_error 同一口径）
fn status_error(status: u16, body: &str) -> String {
    let detail: String = body.chars().take(300).collect();
    let msg = format!("API error (status {status}): {detail}");
    if status == 401 || status == 403 {
        format!("{msg}（认证失败：检查 API key 是否设置且有效）")
    } else {
        msg
    }
}

/// 翻页上限：只在响应说 has_more 时继续往后翻（Anthropic 的 /v1/models 一页默认只回
/// 20 个）。20 页远超任何单个网关的模型数——这个数防的是服务端游标原地打转
const MAX_PAGES: usize = 20;

/// 一次探测请求要带的东西：自定义 header（含 Authorization = 用户接管鉴权，不再自动
/// 加 Bearer；`${session_id}` 占位的头探测时没有会话，按「拿不到标识就不发」处理）
/// 与协议对应的认证头
struct Probe<'a> {
    http: &'a reqwest::Client,
    headers: &'a HashMap<String, String>,
    info: &'a EndpointInfo,
    auth: ListAuth,
    api_key: &'a str,
    has_authorization_header: bool,
}

impl Probe<'_> {
    fn get(&self, url: &str) -> reqwest::RequestBuilder {
        let mut req = self.http.get(url).header("Accept", "application/json");
        for (k, v) in self.headers {
            if let Some(value) = wem_agent_core::model::http::resolve_session_placeholder(v, None) {
                req = req.header(k, value);
            }
        }
        let bearer = |req: reqwest::RequestBuilder| {
            if !self.api_key.is_empty() && !self.has_authorization_header {
                req.header("Authorization", format!("Bearer {}", self.api_key))
            } else {
                req
            }
        };
        match self.auth {
            ListAuth::Bearer => bearer(req),
            ListAuth::Protocol => match self.info.protocol {
                ModelApiKind::AnthropicMessages => {
                    // Anthropic 消息端点的鉴权头组合，列表端点同款
                    req.header("x-api-key", self.api_key)
                        .header("anthropic-version", "2023-06-01")
                }
                ModelApiKind::Chat | ModelApiKind::Responses => bearer(req),
            },
        }
    }
}

/// 一页名单：`(模型 id, 下一页游标)`。游标只在 has_more 为真且给了 last_id 时才有
///（Anthropic GET /v1/models 的分页形态：响应 has_more + last_id，请求 after_id）
fn page_of(page: &serde_json::Value) -> (Vec<String>, Option<String>) {
    let ids = page
        .get("data")
        .and_then(|data| data.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|m| m.get("id").and_then(|id| id.as_str()))
                .map(str::trim)
                .filter(|id| !id.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let more = page
        .get("has_more")
        .and_then(|more| more.as_bool())
        .unwrap_or(false);
    let next = if more {
        page.get("last_id")
            .and_then(|last| last.as_str())
            .map(str::to_string)
    } else {
        None
    };
    (ids, next)
}

/// 翻页地址：在原查询串上追加 after_id（用 Url 拼，原本带查询参数的端点不会被顶掉，
/// 模型 id 里的字符按 URL 规则转义）
fn with_after_id(url: &str, after_id: &str) -> Option<String> {
    let mut parsed = reqwest::Url::parse(url).ok()?;
    parsed.query_pairs_mut().append_pair("after_id", after_id);
    Some(parsed.to_string())
}

/// 名单排序与去重：大小写不敏感地排（网关把模型名大小写混写时仍是一段一段的），
/// 完全相同的 id 只留一个（翻页交界处可能重来一条）
fn sorted_unique(mut ids: Vec<String>) -> Vec<String> {
    ids.sort_by(|a, b| {
        a.to_lowercase()
            .cmp(&b.to_lowercase())
            .then_with(|| a.cmp(b))
    });
    ids.dedup();
    ids
}

/// 从服务商的模型列表接口拉名字。
///
/// 只回名字、不带能力——这些名字只是表单的候选，不能当能力来源（能力必须由用户
/// 按模型声明补全，缺了注册时按模型点名报错）；任何地方都不许拿它填 capabilities
pub async fn fetch_model_list(info: &EndpointInfo) -> Result<Vec<String>, String> {
    if info.base_url.trim().is_empty() {
        return Err("接口地址（base_url）为空，先在表单里填好".into());
    }
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(concat!("wem/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("HTTP 客户端构造失败: {e}"))?;
    // 自定义 header 先垫底（含 Authorization = 用户接管鉴权，不再自动加 Bearer）
    let headers = info.headers_hashmap();
    let has_authorization_header = headers
        .keys()
        .any(|k| k.eq_ignore_ascii_case("authorization"));
    let api_key = info.api_key().unwrap_or_default();

    let candidates = candidates_of(info);
    let mut last_err: Option<String> = None;
    // 所有候选都 404：这个地址根本没有列表接口（不是地址写错），报错里点明怎么办
    let mut all_not_found = true;
    for (url, auth) in &candidates {
        let probe = Probe {
            http: &http,
            headers: &headers,
            info,
            auth: *auth,
            api_key: &api_key,
            has_authorization_header,
        };
        let mut ids: Vec<String> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let page_url = match cursor.as_deref() {
                None => url.clone(),
                Some(after) => match with_after_id(url, after) {
                    Some(next) => next,
                    // 地址拼不出游标：手上这几页已经够用
                    None => break,
                },
            };
            let resp = match probe.get(&page_url).send().await {
                Ok(resp) => resp,
                // 一个候选连不上不等于地址写错：同一条 base_url 还有别的候选（/v1/models、
                // 站点根），记下这一次的结果接着试
                Err(error) => {
                    all_not_found = false;
                    last_err = Some(format!(
                        "连接失败: {error}（请求 {page_url}；检查接口地址和网络）"
                    ));
                    break;
                }
            };
            let status = resp.status();
            if !status.is_success() {
                if status.as_u16() != 404 {
                    all_not_found = false;
                }
                let body_text = resp.text().await.unwrap_or_default();
                last_err = Some(format!(
                    "{}（请求 {page_url} 返回 {status}）",
                    status_error(status.as_u16(), &body_text)
                ));
                break;
            }
            all_not_found = false;
            let parsed: serde_json::Value = match resp.json().await {
                Ok(parsed) => parsed,
                // 200 却不是 JSON（网关的错误页）：换下一个候选再试
                Err(error) => {
                    last_err = Some(format!("响应不是合法 JSON: {error}（请求 {page_url}）"));
                    break;
                }
            };
            // 部分平台把 404 包在 200 响应体里（智谱 anthropic 端点返回
            // {"code":500,"msg":"404"}，HTTP 层是 200）——data 为空说明端点
            // 不对，继续试下一个候选；全部候选都空才报错
            let (page_ids, next) = page_of(&parsed);
            if page_ids.is_empty() {
                if ids.is_empty() {
                    last_err = Some(format!(
                        "接口通了但没返回任何模型（data 数组为空，请求 {page_url}）"
                    ));
                }
                break;
            }
            ids.extend(page_ids);
            // 游标原地打转（服务端不认 after_id）就停：下一页只会是同一份
            match next {
                Some(after) if cursor.as_deref() != Some(after.as_str()) => {
                    cursor = Some(after);
                }
                _ => break,
            }
        }
        if !ids.is_empty() {
            return Ok(sorted_unique(ids));
        }
    }
    let detail = last_err.unwrap_or_else(|| "所有候选端点均失败".into());
    Err(if all_not_found {
        format!("{detail}（该地址没有模型列表接口：模型 id 请按服务商文档手工填写）")
    } else {
        detail
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn models_url_trims_trailing_slash() {
        assert_eq!(
            models_url("https://api.deepseek.com"),
            "https://api.deepseek.com/models"
        );
        assert_eq!(
            models_url("https://api.openai.com/v1/"),
            "https://api.openai.com/v1/models"
        );
    }

    #[test]
    fn status_error_adds_hint_on_auth_failure() {
        let plain = status_error(500, "oops");
        assert!(!plain.contains("认证失败"));
        let auth = status_error(401, "Authentication Fails");
        assert!(auth.contains("认证失败"));
    }

    #[test]
    fn anthropic_candidates_cover_v1_and_plain() {
        let urls = |base: &str| -> Vec<(String, ListAuth)> { anthropic_candidates(base) };
        // base_url 带 /v1（官方形态）→ 只有 {base}/models
        assert_eq!(
            urls("https://api.anthropic.com/v1"),
            vec![(
                "https://api.anthropic.com/v1/models".to_string(),
                ListAuth::Protocol
            )]
        );
        // base_url 不带 /v1（智谱兼容形态）→ 协议路径下两个候选，再兜底站点根（Bearer）
        assert_eq!(
            urls("https://open.bigmodel.cn/api/anthropic"),
            vec![
                (
                    "https://open.bigmodel.cn/api/anthropic/models".to_string(),
                    ListAuth::Protocol
                ),
                (
                    "https://open.bigmodel.cn/api/anthropic/v1/models".to_string(),
                    ListAuth::Protocol
                ),
                (
                    "https://open.bigmodel.cn/models".to_string(),
                    ListAuth::Bearer
                )
            ]
        );
        // 尾斜杠不影响
        assert_eq!(
            urls("https://api.deepseek.com/anthropic/"),
            vec![
                (
                    "https://api.deepseek.com/anthropic/models".to_string(),
                    ListAuth::Protocol
                ),
                (
                    "https://api.deepseek.com/anthropic/v1/models".to_string(),
                    ListAuth::Protocol
                ),
                (
                    "https://api.deepseek.com/models".to_string(),
                    ListAuth::Bearer
                )
            ]
        );
    }

    /// 模拟智谱行为：不带 /v1 的端点返回「200 壳 404」（data 空），
    /// 带 /v1 的端点返回真实模型。验证 fetch 能兜底到 /v1。
    #[tokio::test]
    async fn fetch_falls_back_to_v1_when_plain_returns_empty_shell() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/api/anthropic");

        // mock 服务器：/api/anthropic/models → 200 壳（data 空）；
        // /api/anthropic/v1/models → 真实列表
        let server = tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 1024];
                let _ = sock.read(&mut buf).await.unwrap();
                let req = String::from_utf8_lossy(&buf);
                let path = req.split_whitespace().nth(1).unwrap_or("");
                let body = if path.ends_with("/v1/models") {
                    r#"{"data":[{"id":"glm-4.6"},{"id":"glm-5.2"}]}"#
                } else {
                    r#"{"code":500,"msg":"404 NOT_FOUND","success":false}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let mut info = EndpointInfo::blank("glm");
        info.base_url = base;
        info.protocol = ModelApiKind::AnthropicMessages;
        info.api_key = Some("test-key".into());
        let models = fetch_model_list(&info).await.unwrap();
        assert_eq!(models, vec!["glm-4.6", "glm-5.2"]);

        server.abort();
    }

    /// 模拟 DeepSeek 行为：anthropic 路径下的两个候选都 404，同一 host 根路径的
    /// /models 要 Bearer 才有名单（x-api-key 不给）。验证 fetch 兜底到站点根，
    /// 而且那一次带的是 Bearer 而不是 anthropic 的鉴权头
    #[tokio::test]
    async fn fetch_falls_back_to_the_root_models_endpoint_with_bearer() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/anthropic");

        let server = tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let (status, body) = if path == "/models" {
                    if req.contains("authorization: bearer test-key") {
                        (
                            "200 OK",
                            r#"{"object":"list","data":[{"id":"deepseek-flash"}]}"#,
                        )
                    } else {
                        ("401 Unauthorized", r#"{"error":"no bearer"}"#)
                    }
                } else {
                    ("404 Not Found", r#"{"error":{"type":"not_found_error"}}"#)
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let mut info = EndpointInfo::blank("deepseek");
        info.base_url = base;
        info.protocol = ModelApiKind::AnthropicMessages;
        info.api_key = Some("test-key".into());
        let models = fetch_model_list(&info).await.unwrap();
        assert_eq!(models, vec!["deepseek-flash"]);

        server.abort();
    }

    /// 所有候选都 404：报错要点明「这个地址没有列表接口」，把人引到手工填写，
    /// 而不是让人以为地址或 key 配错了
    #[tokio::test]
    async fn every_candidate_not_found_tells_to_fill_model_ids_by_hand() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/anthropic");

        let server = tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 1024];
                let _ = sock.read(&mut buf).await.unwrap();
                let body = r#"{"error":"not found"}"#;
                let resp = format!(
                    "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let mut info = EndpointInfo::blank("nowhere");
        info.base_url = base;
        info.protocol = ModelApiKind::AnthropicMessages;
        info.api_key = Some("test-key".into());
        let error = fetch_model_list(&info).await.unwrap_err();
        assert!(
            error.contains("没有模型列表接口") && error.contains("手工填写"),
            "{error}"
        );
        assert!(!error.contains("认证失败"), "404 不是认证问题：{error}");

        server.abort();
    }

    /// Anthropic 的 /v1/models 一页默认只回 20 个（has_more + last_id）：按 after_id 把
    /// 后面的页也拉回来，而不是停在第一页
    #[tokio::test]
    async fn fetch_follows_has_more_pages() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/api/anthropic");

        let server = tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let target = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let body = if target.contains("after_id=glm-4.6") {
                    r#"{"data":[{"id":"glm-5.2"}],"has_more":false}"#
                } else if target.ends_with("/v1/models") {
                    r#"{"data":[{"id":"glm-5.2"}],"has_more":false}"#
                } else {
                    r#"{"data":[{"id":"glm-4.6"}],"has_more":true,"last_id":"glm-4.6"}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let mut info = EndpointInfo::blank("glm");
        info.base_url = base;
        info.protocol = ModelApiKind::AnthropicMessages;
        info.api_key = Some("test-key".into());
        let models = fetch_model_list(&info).await.unwrap();
        assert_eq!(models, vec!["glm-4.6", "glm-5.2"]);

        server.abort();
    }

    /// 一个候选回的不是 JSON（网关的 HTML 错误页）：换下一个候选，不把整次探测判死
    #[tokio::test]
    async fn a_non_json_candidate_falls_through_to_the_next_one() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}/api/anthropic");

        let server = tokio::spawn(async move {
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buf = vec![0u8; 1024];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let target = req.split_whitespace().nth(1).unwrap_or("").to_string();
                let body = if target.ends_with("/v1/models") {
                    r#"{"data":[{"id":"glm-5.2"}]}"#
                } else {
                    "<html>bad gateway</html>"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let mut info = EndpointInfo::blank("glm");
        info.base_url = base;
        info.protocol = ModelApiKind::AnthropicMessages;
        info.api_key = Some("test-key".into());
        let models = fetch_model_list(&info).await.unwrap();
        assert_eq!(models, vec!["glm-5.2"]);

        server.abort();
    }
}
