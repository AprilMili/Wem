//! GET /file?path=… — 把磁盘上的一份文件按原始字节交回去（图片与 PDF 的查看通道）。
//!
//! 渲染端不碰本地文件系统，而 fs.read 是 UTF-8 文本的 RPC（二进制只回标记不给正文），
//! 图片 <img> 与浏览器的 PDF 查看器又只认 HTTP 地址：所以字节走这个端点，其余 RPC 不变。
//! 路径策略与 fs.read 同一条：绝对路径、canonicalize 展开符号链接、拒绝目录、过 read_file
//! 权限门（Ask 与 Deny 一致拒绝，没有审批窗口）。fs.read 的根是打开着的文件夹，这里没有
//! 那个参数，拿文件自己的父目录当引擎的工作目录——同一目录下的 .wem/permissions.json 照常生效。
//!
//! 跨源头与 /assets 共用 server::check_origin：不带 Origin 的（<img>、本机工具）放行；
//! 带的只放行本机来源（回环 http(s)、file://、null），回环来源回写 Access-Control-Allow-Origin。
//! 不做 Range：PDF 查看器整文件加载，分段读取用不上。

use std::path::Path;

use axum::extract::Query;
use axum::http::{HeaderMap, HeaderName, StatusCode, header};
use axum::response::{IntoResponse, Response};
use serde::Deserialize;

use wem_agent::agent::permission::{Decision, ToolFacts, engine_for};

use super::server::{check_origin, with_cors};

#[derive(Deserialize)]
pub(crate) struct FileParams {
    path: String,
}

#[derive(Debug, thiserror::Error)]
enum ServeError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Internal(String),
}

enum Reply {
    Body {
        mime: &'static str,
        etag: String,
        bytes: Vec<u8>,
    },
    NotModified {
        etag: String,
    },
}

/// 查一个文件的字节。`if_none_match` 是浏览器带来的 If-None-Match 原值（没有就是 None）
pub(crate) async fn file(Query(params): Query<FileParams>, headers: HeaderMap) -> Response {
    let cors = match check_origin(&headers) {
        Ok(cors) => cors,
        Err(()) => return (StatusCode::FORBIDDEN, "origin not allowed").into_response(),
    };
    let if_none_match = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok());
    let response = match serve(&params.path, if_none_match).await {
        Ok(Reply::Body { mime, etag, bytes }) => (
            [
                (header::CONTENT_TYPE, mime.to_string()),
                (header::CONTENT_LENGTH, bytes.len().to_string()),
                (header::ETAG, etag),
                (header::CACHE_CONTROL, "no-cache".to_string()),
                (
                    HeaderName::from_static("x-content-type-options"),
                    "nosniff".to_string(),
                ),
            ],
            bytes,
        )
            .into_response(),
        Ok(Reply::NotModified { etag }) => (
            StatusCode::NOT_MODIFIED,
            [
                (header::ETAG, etag),
                (header::CACHE_CONTROL, "no-cache".to_string()),
            ],
        )
            .into_response(),
        Err(error) => {
            let status = match &error {
                ServeError::BadRequest(_) => StatusCode::BAD_REQUEST,
                ServeError::Forbidden(_) => StatusCode::FORBIDDEN,
                ServeError::NotFound(_) => StatusCode::NOT_FOUND,
                ServeError::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
            };
            (status, error.to_string()).into_response()
        }
    };
    with_cors(response, cors)
}

async fn serve(raw: &str, if_none_match: Option<&str>) -> Result<Reply, ServeError> {
    let requested = Path::new(raw);
    if raw.is_empty() || !requested.is_absolute() {
        return Err(ServeError::BadRequest("需要绝对路径".to_string()));
    }
    let target = tokio::fs::canonicalize(requested)
        .await
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => ServeError::NotFound(format!("找不到 {raw}")),
            _ => ServeError::Internal(format!("解析路径失败：{error}")),
        })?;
    let meta = tokio::fs::metadata(&target)
        .await
        .map_err(|error| ServeError::Internal(format!("读取元数据失败：{error}")))?;
    if meta.is_dir() {
        return Err(ServeError::BadRequest(format!("这是一个目录：{raw}")));
    }
    authorize(&target).await?;

    // ETag = <mtime>-<len>：磁盘上的内容变了，mtime 或长度必然变，浏览器的 If-None-Match 自然失效
    let mtime_nanos = meta
        .modified()
        .map_err(|error| ServeError::Internal(format!("读不到修改时间：{error}")))?
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|error| ServeError::Internal(format!("修改时间不可用：{error}")))?
        .as_nanos();
    let bytes = tokio::fs::read(&target)
        .await
        .map_err(|error| ServeError::Internal(format!("读取失败：{error}")))?;
    let etag = format!("\"{mtime_nanos}-{}\"", bytes.len());
    if if_none_match.is_some_and(|value| matches_etag(value, &etag)) {
        return Ok(Reply::NotModified { etag });
    }
    Ok(Reply::Body {
        mime: mime_for(&target),
        etag,
        bytes,
    })
}

/// 权限门：与 fs.read 用同一个引擎、同一个工具名、同一条判定
async fn authorize(target: &Path) -> Result<(), ServeError> {
    let path = wem_layout::strip_verbatim(target);
    let parent = path
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| ServeError::BadRequest("路径没有父目录".to_string()))?;
    let decision = tokio::task::spawn_blocking(move || {
        let engine = engine_for(&parent);
        let paths = [path];
        engine.check(&ToolFacts {
            name: "read_file",
            paths: &paths,
            command: None,
            provider_verdict: None,
        })
    })
    .await
    .map_err(|error| ServeError::Internal(format!("权限判定异常退出：{error}")))?;
    match decision {
        Decision::Allow { .. } => Ok(()),
        Decision::Ask { message, .. } | Decision::Deny { message, .. } => {
            tracing::warn!(path = %target.display(), "按路径取文件被权限门拦下");
            Err(ServeError::Forbidden(message))
        }
    }
}

/// If-None-Match 可能是一串列表、带 W/ 弱前缀或 `*`
fn matches_etag(header_value: &str, etag: &str) -> bool {
    header_value.split(',').any(|candidate| {
        let candidate = candidate.trim();
        candidate == "*" || candidate.strip_prefix("W/").unwrap_or(candidate) == etag
    })
}

/// Content-Type 按扩展名认：图片、PDF 与常见音视频；认不出（或没有扩展名）给八位字节流
fn mime_for(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "pdf" => "application/pdf",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use axum::http::HeaderValue;

    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";

    fn query(path: &Path) -> Query<FileParams> {
        Query(FileParams {
            path: path.to_string_lossy().into_owned(),
        })
    }

    async fn call(path: &Path, if_none_match: Option<&str>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut headers = HeaderMap::new();
        if let Some(value) = if_none_match {
            headers.insert(header::IF_NONE_MATCH, HeaderValue::from_str(value).unwrap());
        }
        let response = file(query(path), headers).await;
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, headers, bytes.to_vec())
    }

    /// 一份文件放在独占临时目录里；目录绑到返回值上活到用例结尾，才删得掉
    fn fixture(name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        (dir, path)
    }

    #[tokio::test]
    async fn an_image_is_served_with_its_type_etag_and_cache_headers() {
        let (_dir, path) = fixture("shot.png", PNG);

        let (status, headers, body) = call(&path, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers.get(header::CONTENT_TYPE).unwrap(), "image/png");
        assert_eq!(
            headers.get(header::CONTENT_LENGTH).unwrap(),
            &HeaderValue::from_str(&PNG.len().to_string()).unwrap(),
            "Content-Length 必给，且等于实际字节数"
        );
        assert_eq!(headers.get(header::CACHE_CONTROL).unwrap(), "no-cache");
        assert_eq!(
            headers.get("x-content-type-options").unwrap(),
            "nosniff",
            "按扩展名给的类型，浏览器不得再嗅探"
        );
        let etag = headers.get(header::ETAG).unwrap().to_str().unwrap();
        assert!(
            etag.starts_with('"') && etag.ends_with('"'),
            "ETag 是带引号的实体标签: {etag}"
        );
        let inner = etag.trim_matches('"');
        let (mtime, len) = inner.rsplit_once('-').unwrap();
        assert!(mtime.parse::<u128>().is_ok(), "前半是 mtime: {inner}");
        assert_eq!(len, PNG.len().to_string(), "后半是长度: {inner}");
        assert_eq!(body, PNG);
    }

    #[tokio::test]
    async fn the_type_follows_the_extension_and_unknown_is_octet_stream() {
        let (_pdf_dir, pdf) = fixture("paper.PDF", b"%PDF-1.7\n");
        let (status, headers, _) = call(&pdf, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            headers.get(header::CONTENT_TYPE).unwrap(),
            "application/pdf"
        );

        let (_dir, unknown) = fixture("notes.unknown", b"hello");
        let (_, headers, body) = call(&unknown, None).await;
        assert_eq!(
            headers.get(header::CONTENT_TYPE).unwrap(),
            "application/octet-stream"
        );
        assert_eq!(headers.get("x-content-type-options").unwrap(), "nosniff");
        assert_eq!(body, b"hello");
    }

    #[tokio::test]
    async fn a_matching_if_none_match_answers_not_modified() {
        let (_dir, path) = fixture("shot.png", PNG);
        let (_, headers, _) = call(&path, None).await;
        let etag = headers
            .get(header::ETAG)
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();

        let (status, headers, body) = call(&path, Some(&etag)).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);
        assert!(body.is_empty(), "304 不带正文");
        assert_eq!(headers.get(header::ETAG).unwrap(), etag.as_str());

        let _ = std::fs::write(&path, b"changed content").unwrap();
        let (status, _, body) = call(&path, Some(&etag)).await;
        assert_eq!(status, StatusCode::OK, "文件变了，旧 ETag 不再匹配");
        assert_eq!(body, b"changed content");
    }

    #[tokio::test]
    async fn a_directory_a_relative_path_and_a_missing_file_are_refused_with_distinct_codes() {
        let dir = tempfile::tempdir().unwrap();

        let (status, _, _) = call(dir.path(), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "目录不收");

        let response = file(
            Query(FileParams {
                path: "relative/shot.png".to_string(),
            }),
            HeaderMap::new(),
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "必须是绝对路径");

        let (status, _, _) = call(&dir.path().join("没有.png"), None).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_deny_rule_for_read_file_turns_into_forbidden() {
        crate::tests::init_test_data_root();
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".wem")).unwrap();
        std::fs::write(
            dir.path().join(".wem").join("permissions.json"),
            r#"{"deny": ["read_file"]}"#,
        )
        .unwrap();
        let path = dir.path().join("shot.png");
        std::fs::write(&path, PNG).unwrap();

        let (status, _, body) = call(&path, None).await;
        assert_eq!(
            status,
            StatusCode::FORBIDDEN,
            "与 fs.read 同一个权限门：deny read_file 就不给字节；正文：{}",
            String::from_utf8_lossy(&body)
        );
    }

    #[tokio::test]
    async fn a_foreign_origin_is_refused_and_a_loopback_one_gets_cors() {
        let (_dir, path) = fixture("shot.png", PNG);
        let origin = |value: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::ORIGIN, HeaderValue::from_str(value).unwrap());
            headers
        };

        let evil = file(query(&path), origin("https://evil.example")).await;
        assert_eq!(
            evil.status(),
            StatusCode::FORBIDDEN,
            "外部网页带 Origin 不下发字节"
        );

        let local = file(query(&path), origin("http://127.0.0.1:5173")).await;
        assert_eq!(
            local.status(),
            StatusCode::OK,
            "回环来源（开发期 vite 源）放行"
        );
        assert_eq!(
            local
                .headers()
                .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
                .unwrap(),
            "http://127.0.0.1:5173"
        );

        let desktop = file(query(&path), origin("file://")).await;
        assert_eq!(desktop.status(), StatusCode::OK, "Electron 生产页放行");
        assert_eq!(
            desktop.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN),
            None,
            "file:// 不回写 Access-Control-Allow-Origin"
        );

        let bare = file(query(&path), HeaderMap::new()).await;
        assert_eq!(bare.status(), StatusCode::OK, "<img> 不带 Origin，照常放行");
        assert_eq!(
            bare.headers().get(header::ACCESS_CONTROL_ALLOW_ORIGIN),
            None
        );
    }
}
