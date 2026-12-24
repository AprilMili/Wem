//! JSON-RPC 2.0 编解码 — daemon 与客户端共用的单一实现
//!
//! 消息形状（Request / Response / Notification）与错误码在这一个文件定义，
//! 两端只做各自的 socket 管理，不再各自拼 JSON（对齐 Pi 的 protocol 包职责）。
//! serde 的 Tag 形态：serde(tag = "method") 手动实现（tag 内容因类型而异）。

use serde::{Deserialize, Serialize};

/// 协议语义版本（不兼容的协议变更时 +1；git 哈希标识构建，这个标识语义）。
/// server.info 返回、客户端连接时对比——语义版本不一致说明两端协议对不上。
///
/// 2：`workspaces.open` 改成只打开已初始化的文件夹（没初始化回 -32004），初始化归
/// `workspaces.init`；同时新增 workspaces.discover、documents.open_file/save_file、
/// blocks.insert_many。按 1 连上来的旧客户端会把没初始化的文件夹当成已打开，新客户端也
/// 调不到新方法
/// 3：删除 documents.collect；知识库只靠移动文件进出
pub const PROTOCOL_VERSION: u32 = 3;

// ─── 错误码（JSON-RPC 2.0 标准码 + 业务扩展段 -32xxx）──────────

pub const PARSE_ERROR: i64 = -32700;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;
/// wem 扩展段：请求体引用的资源不存在（会话 id / 文档 id 等）
pub const NOT_FOUND: i64 = -32001;
/// wem 扩展段：调用方读到的版本已经旧了，它要改的东西在它读过之后被别人改过。
/// 重读之后再改
pub const VERSION_CONFLICT: i64 = -32002;
/// wem 扩展段：要打开的东西还没有初始化。文件夹在，但它还不是工作空间（没有 .wem）。
/// 客户端凭它提示「在这里初始化工作空间」
pub const NOT_INITIALIZED: i64 = -32004;

// ─── 消息形状 ─────────────────────────────────────────────────

/// 报文 id（JSON-RPC 允许数字或字符串）。Null 只有服务端在「认不出请求的 id」
/// 时用：请求体根本不是合法 JSON，拿不到对方的 id，回包的 id 必须是 null
/// （JSON-RPC 2.0 对 parse error / invalid request 的规定）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Id {
    Null,
    Num(i64),
    Str(String),
}

/// 客户端 → 服务端的调用
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Request {
    pub jsonrpc: String,
    pub id: Id,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

impl Request {
    pub fn new(id: Id, method: &str, params: serde_json::Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            method: method.into(),
            params,
        }
    }
}

/// 服务端 → 客户端的调用结果
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Response {
    pub jsonrpc: String,
    pub id: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<RpcError>,
}

impl Response {
    pub fn success(id: Id, result: serde_json::Value) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: Some(result),
            error: None,
        }
    }

    pub fn error(id: Id, code: i64, message: String) -> Self {
        Self {
            jsonrpc: "2.0".into(),
            id,
            result: None,
            error: Some(RpcError { code, message }),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

/// 参数直接内联的通知：params 是实现了 Serialize 的具体类型，省掉
/// 「先 to_value 建整棵 Value 树、再 to_string 遍历它」的中间结构。
/// 流式事件按条推送（每秒几十上百条 × 每连接），值得少一次分配与遍历
#[derive(serde::Serialize)]
pub struct NotificationRef<'a, T: serde::Serialize> {
    pub jsonrpc: &'static str,
    pub method: &'a str,
    pub params: &'a T,
}

impl<'a, T: serde::Serialize> NotificationRef<'a, T> {
    pub fn new(method: &'a str, params: &'a T) -> Self {
        Self {
            jsonrpc: "2.0",
            method,
            params,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Id, PARSE_ERROR, Request, Response};

    /// JSON-RPC 2.0：认不出请求的 id（parse error）时回包写 null，不拿 0 冒充一个编号
    #[test]
    fn parse_error_response_carries_a_null_id() {
        let response = Response::error(Id::Null, PARSE_ERROR, "not json".into());
        assert_eq!(
            serde_json::to_value(&response).unwrap(),
            serde_json::json!({
                "jsonrpc": "2.0",
                "id": null,
                "error": { "code": PARSE_ERROR, "message": "not json" },
            })
        );
    }

    /// 两种请求 id 原样往返；null 也能读进来（客户端拿它当普通 id 回带）
    #[test]
    fn request_ids_round_trip_as_number_string_or_null() {
        for id in [Id::Num(7), Id::Str("abc".into()), Id::Null] {
            let request = Request::new(id.clone(), "session.send", serde_json::json!({}));
            let wire = serde_json::to_value(&request).unwrap();
            assert_eq!(wire["id"], serde_json::to_value(&id).unwrap());
            let parsed: Request = serde_json::from_value(wire).unwrap();
            assert_eq!(parsed.id, id);
        }
    }
}
