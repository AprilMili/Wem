//! fs.list / fs.read / fs.stat：工作目录的只读视图。
//!
//! 桌面端的文件树与代码预览走这里（原来走 preload 的本地 fs）。三条都只读，
//! 没有写入接口；边界与权限在会话层判（路径必须落在工作目录内，并过 read_file
//! 工具那同一个权限引擎），这一层只解参数、翻错误。

use serde::Deserialize;
use serde_json::Value;

use crate::api::error::AppError;
use crate::api::wire::connection::WsState;
use crate::api::wire::projection::outbound::{
    directory_listing_view, file_content_view, file_stat_view,
};
use crate::api::wire::reply::{decode, to_value};

use wem_agent::agent::sessions::FileViewError;

#[derive(Deserialize)]
struct PathParams {
    session_id: String,
    /// 绝对路径，或相对工作目录的路径；空串 = 工作目录本身
    path: String,
}

#[derive(Deserialize)]
struct ListParams {
    session_id: String,
    path: String,
    /// 从第几条开始（按名字排序后切）。分页稳定：同一目录两次调用顺序一致
    #[serde(default)]
    offset: usize,
    /// 这一页最多几条；缺省与上限都是 500
    #[serde(default)]
    limit: Option<usize>,
}

/// fs.list：列一层目录（条目带大小与修改时间，带「被截断」标记）
pub(crate) async fn list(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: ListParams = decode(params)?;
    let listing = state
        .daemon
        .session_manager
        .fs_list(&p.session_id, &p.path, p.offset, p.limit)
        .await
        .map_err(view_error)?;
    to_value(directory_listing_view(&listing))
}

/// fs.read：读一个文件（二进制只给标记；超上限给截断标记与真实大小）
pub(crate) async fn read(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: PathParams = decode(params)?;
    let file = state
        .daemon
        .session_manager
        .fs_read(&p.session_id, &p.path)
        .await
        .map_err(view_error)?;
    to_value(file_content_view(&file))
}

/// fs.stat：存在性、大小、修改时间、是文件还是目录
pub(crate) async fn stat(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: PathParams = decode(params)?;
    let stat = state
        .daemon
        .session_manager
        .fs_stat(&p.session_id, &p.path)
        .await
        .map_err(view_error)?;
    to_value(file_stat_view(&stat))
}

/// 只读视图的失败 → 接口错误。「不存在」与「不许看」必须分开：前者客户端刷新
/// 列表，后者它得说清是权限门拒的（换路径没用）
fn view_error(error: FileViewError) -> AppError {
    match error {
        FileViewError::NotFound(message) => AppError::NotFound(message),
        FileViewError::Denied(message) => AppError::BadRequest(format!("路径不可读：{message}")),
        FileViewError::BadRequest(message) => AppError::BadRequest(message),
    }
}
