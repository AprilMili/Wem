//! Provider 共享 HTTP 客户端。
//!
//! Provider 实例按 Turn 构造，但 TCP/TLS 连接池应该跨 Turn 复用。这里提供
//! 进程级共享的 reqwest Client，并把自定义 header 的应用规则收在一处。

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;

use eventsource_stream::Eventsource;
use futures::StreamExt;
use reqwest::{Client, RequestBuilder};

use wem_agent_core::model::{
    GenerationEvent, GenerationEventStream, ModelApiError, api_error_with_retry_after,
    network_error, rate_limit_error,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// 等第一个字节的上限。推理模型可能长时间思考，期间只有 SSE 的保活注释，
/// 所以给得宽；超过它说明请求根本没被接住。
const STREAM_FIRST_BYTE_TIMEOUT: Duration = Duration::from_secs(300);

/// 两个 chunk 之间的空闲上限。正常流式输出几乎连续，两分钟没有任何字节只能
/// 是连接已经半死——服务端既不返回也不关连接时，读会永远阻塞在那里。
const STREAM_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

pub(crate) fn shared_client() -> &'static Client {
    static CLIENT: OnceLock<Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .tcp_nodelay(true)
            // 网关按 User-Agent 认客户端：reqwest 默认的库名会被当成通用 SDK 挡掉
            .user_agent(concat!("wem/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("reqwest default TLS HTTP client must build")
    })
}

/// header 名和值是否都能进入 HTTP 请求。配置装配层用它提前诊断错误。
pub fn is_valid_header(name: &str, value: &str) -> bool {
    reqwest::header::HeaderName::from_bytes(name.as_bytes()).is_ok()
        && reqwest::header::HeaderValue::from_str(value).is_ok()
}

/// header 值里的会话标识占位符。只此一个，头名不参与替换，也没有别的模板语法。
const SESSION_ID_PLACEHOLDER: &str = "${session_id}";

/// 把配置里的自定义 headers 加到请求上。调用前的装配层已保证 header 合法。
///
/// session_key 是本轮的会话级标识（调用方传 EndpointConfig.prompt_cache_key）：
/// 值里的 ${session_id} 全部换成它。没有 key 时带占位的头整条不发——没有会话就
/// 没有会话头，把字面量占位发出去等于发了个错值。
pub(crate) fn apply_headers(
    request: RequestBuilder,
    headers: &HashMap<String, String>,
    session_key: Option<&str>,
) -> RequestBuilder {
    headers.iter().fold(request, |request, (name, value)| {
        debug_assert!(
            is_valid_header(name, value),
            "header validated during assembly: {name}"
        );
        // 带占位的值在知道会话标识之前不能进请求（没有 key 这一条就不发）
        let Some(value) = resolve_session_placeholder(value, session_key) else {
            return request;
        };
        if let (Ok(name), Ok(value)) = (
            reqwest::header::HeaderName::from_bytes(name.as_bytes()),
            reqwest::header::HeaderValue::from_str(&value),
        ) {
            request.header(name, value)
        } else {
            request
        }
    })
}

/// 值里的 ${session_id} 换成 key。没有占位符就原样返回；有占位符但没有 key
/// 返回 None，调用方据此判定这一条头不发。没有会话的调用（模型列表探测）传 None：
/// 同一条规则，占位不会以字面量发出去
pub fn resolve_session_placeholder(value: &str, session_key: Option<&str>) -> Option<String> {
    if !value.contains(SESSION_ID_PLACEHOLDER) {
        return Some(value.to_string());
    }
    session_key.map(|key| value.replace(SESSION_ID_PLACEHOLDER, key))
}

/// 发送 Provider 请求并统一 HTTP 状态映射。协议差异留在 body/parser；
/// 429、retry-after、认证失败和普通 API 错误只有这一处。
pub(crate) async fn send(request: RequestBuilder) -> Result<reqwest::Response, ModelApiError> {
    let response = request.send().await.map_err(network_error)?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let code = status.as_u16();
    let retry_after = response_retry_after(&response);
    // 错误体读失败时按空体上报：状态码与重试建议才是判定依据
    let body = response.text().await.unwrap_or_default();
    Err(status_error(code, retry_after.as_deref(), body))
}

/// 非 2xx 的统一错误映射：429 携带建议重试间隔，其余按 API 错误。
/// 手动检查状态码的调用方（如 Anthropic 的 cache_control 重试分支）复用它。
pub(crate) fn status_error(code: u16, retry_after: Option<&str>, body: String) -> ModelApiError {
    if code == 429 {
        rate_limit_error(retry_after)
    } else {
        // 529 过载与部分 5xx 也带 Retry-After：留给重试层，别在这里丢掉
        api_error_with_retry_after(code, retry_after, body)
    }
}

/// 从响应头读取 Retry-After，读取本身不消费响应体。
pub(crate) fn response_retry_after(response: &reqwest::Response) -> Option<String> {
    response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

pub(crate) fn sse_stream<F>(response: reqwest::Response, mut parse: F) -> GenerationEventStream
where
    F: FnMut(&str) -> Vec<Result<GenerationEvent, ModelApiError>> + Send + 'static,
{
    // 在字节层计时而不是事件层：SSE 的保活注释被解析器当非事件跳过，
    // 按事件计时会把正常的长时间思考误判成断流
    let timed = futures::stream::unfold(
        (Box::pin(response.bytes_stream()), true, false),
        |(mut stream, first, done)| async move {
            if done {
                return None;
            }
            let limit = if first {
                STREAM_FIRST_BYTE_TIMEOUT
            } else {
                STREAM_IDLE_TIMEOUT
            };
            let item = match tokio::time::timeout(limit, stream.next()).await {
                Ok(Some(Ok(bytes))) => Ok(bytes),
                Ok(Some(Err(error))) => Err(network_error(error)),
                Ok(None) => return None,
                Err(_) => Err(ModelApiError::StreamIdle {
                    waited_secs: limit.as_secs(),
                }),
            };
            let first = false;
            let done = item.is_err();
            Some((item, (stream, first, done)))
        },
    );

    let stream = timed.eventsource().flat_map(move |item| {
        let events = match item {
            Ok(event) => parse(&event.data),
            // 传输层的错误已经是 ModelApiError；解析层的（非法 UTF8、坏帧）
            // 归到 StreamParse，不重试——同一条坏流重发也还是坏的
            Err(eventsource_stream::EventStreamError::Transport(error)) => vec![Err(error)],
            Err(other) => vec![Err(ModelApiError::StreamParse(other.to_string()))],
        };
        futures::stream::iter(events)
    });
    Box::pin(stream)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 走一遍 apply_headers 后请求上实际带的头（按名字排序，便于整份比对）。
    /// 只组装请求不发出去，地址只要合法即可。
    fn sent_headers(headers: &[(&str, &str)], session_key: Option<&str>) -> Vec<(String, String)> {
        let headers: HashMap<String, String> = headers
            .iter()
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .collect();
        let request = apply_headers(
            shared_client().get("http://127.0.0.1:1/"),
            &headers,
            session_key,
        )
        .build()
        .expect("固定的测试地址合法，组装请求不会失败");
        let mut pairs: Vec<(String, String)> = request
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_string(),
                    value
                        .to_str()
                        .expect("用例里的 header 值都是可见 ASCII")
                        .to_string(),
                )
            })
            .collect();
        pairs.sort();
        pairs
    }

    #[test]
    fn session_placeholder_is_replaced_with_the_session_key() {
        assert_eq!(
            sent_headers(&[("x-opencode-session", "${session_id}")], Some("main-s1")),
            vec![("x-opencode-session".to_string(), "main-s1".to_string())]
        );
    }

    #[test]
    fn header_carrying_the_placeholder_is_dropped_without_a_session_key() {
        assert_eq!(
            sent_headers(&[("x-opencode-session", "${session_id}")], None),
            Vec::new()
        );
    }

    #[test]
    fn plain_headers_are_sent_unchanged() {
        assert_eq!(
            sent_headers(&[("x-sign", "local"), ("x-price", "$5")], None),
            vec![
                ("x-price".to_string(), "$5".to_string()),
                ("x-sign".to_string(), "local".to_string()),
            ]
        );
    }

    #[test]
    fn every_placeholder_in_a_value_is_replaced() {
        assert_eq!(
            sent_headers(
                &[("x-trace", "${session_id};${session_id}")],
                Some("main-s1")
            ),
            vec![("x-trace".to_string(), "main-s1;main-s1".to_string())]
        );
    }

    /// 只认 ${session_id} 这一个占位：别的花括号写法留成字面量，不当模板语言解
    #[test]
    fn other_braced_words_are_left_literal() {
        assert_eq!(
            sent_headers(&[("x-note", "${session} ${session_id_x}")], Some("main-s1")),
            vec![(
                "x-note".to_string(),
                "${session} ${session_id_x}".to_string()
            )]
        );
    }
}
