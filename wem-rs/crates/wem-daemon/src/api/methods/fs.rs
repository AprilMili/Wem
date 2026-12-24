//! fs.*：文件树的读视图与写操作。
//!
//! 桌面端的文件树与代码预览走这里（原来走 preload 的本地 fs）。读视图三条
//! （list / read / write），写操作三条（create / rename / delete）；边界与权限
//! 在会话层判（路径必须落在允许范围内，并过 read_file / write_file 工具那同一个
//! 权限引擎），这一层只解参数、翻错误、广播 fs.changed。

use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::error::AppError;
use crate::api::wire::connection::WsState;
use crate::api::wire::projection::events::broadcast_fs_changed;
use crate::api::wire::projection::outbound::{
    directory_listing_view, file_content_view, file_write_outcome_view,
};
use crate::api::wire::reply::{decode, to_value};

use wem_agent::agent::permission::engine_for;
use wem_agent::agent::sessions::FileReadError;
use wem_agent::agent::sessions::session::files::{
    fs_create_file_in, fs_create_folder_in, fs_delete_in, fs_list_in, fs_read_in, fs_rename_in,
    fs_write_in,
};
use wem_protocol::wire::agent::files::{FsChangeKind, FsChangeNotification, FsPathView};

#[derive(Deserialize)]
struct PathParams {
    /// 被浏览的文件夹（绝对路径）：文件树是文件夹的属性，不需要先有会话
    folder: String,
    /// 绝对路径，或相对 folder 的路径；空串 = folder 本身
    path: String,
}

#[derive(Deserialize)]
struct ListParams {
    folder: String,
    path: String,
    /// 从第几条开始（按名字排序后切）。分页稳定：同一目录两次调用顺序一致
    #[serde(default)]
    offset: usize,
    /// 这一页最多几条；缺省与上限都是 500
    #[serde(default)]
    limit: Option<usize>,
}

/// fs.list：列一层目录（条目带大小与修改时间，带「被截断」标记）
pub(crate) async fn list(params: &Value) -> Result<Value, AppError> {
    let p: ListParams = decode(params)?;
    let folder = std::path::PathBuf::from(&p.folder);
    let engine = tokio::sync::Mutex::new(engine_for(&folder));
    let listing = fs_list_in(&folder, &engine, &p.path, p.offset, p.limit)
        .await
        .map_err(view_error)?;
    to_value(directory_listing_view(&listing))
}

/// fs.read：读一个文件（二进制只给标记；超上限给截断标记与真实大小）
pub(crate) async fn read(params: &Value) -> Result<Value, AppError> {
    let p: PathParams = decode(params)?;
    let folder = std::path::PathBuf::from(&p.folder);
    let engine = tokio::sync::Mutex::new(engine_for(&folder));
    let file = fs_read_in(&folder, &engine, &p.path)
        .await
        .map_err(view_error)?;
    to_value(file_content_view(&file))
}

#[derive(Deserialize)]
struct WriteParams {
    folder: String,
    path: String,
    content: String,
    /// None = 只许新建（文件已存在就冲突）
    #[serde(default)]
    expected_version: Option<String>,
}

/// fs.write：唯一的写入口。按版本写；成功与冲突都走正常返回（业务分支不用错误码），
/// 错误只留给越界、IO 失败、鉴权
pub(crate) async fn write(params: &Value) -> Result<Value, AppError> {
    let p: WriteParams = decode(params)?;
    let folder = std::path::PathBuf::from(&p.folder);
    let engine = tokio::sync::Mutex::new(engine_for(&folder));
    let outcome = fs_write_in(
        &folder,
        &engine,
        &p.path,
        &p.content,
        p.expected_version.as_deref(),
    )
    .await
    .map_err(view_error)?;
    to_value(file_write_outcome_view(&outcome))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum CreateKind {
    File,
    Folder,
}

#[derive(Deserialize)]
struct CreateParams {
    /// 绝对路径：要新建的文件或文件夹
    path: String,
    kind: CreateKind,
    /// 允许范围（打开着的文件夹）。不给 = 不限范围，按绝对路径与各自的父目录处理
    #[serde(default)]
    folder: Option<String>,
}

#[derive(Deserialize)]
struct RenameParams {
    path: String,
    new_path: String,
    #[serde(default)]
    folder: Option<String>,
}

#[derive(Deserialize)]
struct DeleteParams {
    path: String,
    #[serde(default)]
    folder: Option<String>,
}

/// fs.create：新建空文件或一层文件夹；目标已存在就撞名拒绝（不覆盖）。
/// 成功广播 fs.changed(created)，回 { path }
pub(crate) async fn create(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: CreateParams = decode(params)?;
    let engine = write_engine(p.folder.as_deref(), &p.path);
    let root = p.folder.as_deref().map(Path::new);
    let created = match p.kind {
        CreateKind::File => fs_create_file_in(root, &engine, &p.path).await,
        CreateKind::Folder => fs_create_folder_in(root, &engine, &p.path).await,
    }
    .map_err(write_error)?;
    broadcast_fs_changed(
        &state.connections,
        &FsChangeNotification {
            path: created.clone(),
            kind: FsChangeKind::Created,
            old_path: None,
        },
    )
    .await;
    to_value(FsPathView { path: created })
}

/// fs.rename：移动或改名文件 / 文件夹（含跨目录）；目标已存在就撞名拒绝（不覆盖）。
/// 成功广播 fs.changed(renamed)，回 { path: new_path }
pub(crate) async fn rename(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: RenameParams = decode(params)?;
    let engine = write_engine(p.folder.as_deref(), &p.path);
    let root = p.folder.as_deref().map(Path::new);
    let (old_path, new_path) = fs_rename_in(root, &engine, &p.path, &p.new_path)
        .await
        .map_err(write_error)?;
    broadcast_fs_changed(
        &state.connections,
        &FsChangeNotification {
            path: new_path.clone(),
            kind: FsChangeKind::Renamed,
            old_path: Some(old_path),
        },
    )
    .await;
    to_value(FsPathView { path: new_path })
}

/// fs.delete：把文件 / 文件夹（整棵树）送进系统回收站。成功广播
/// fs.changed(deleted)，回 {}
pub(crate) async fn delete(params: &Value, state: &WsState) -> Result<Value, AppError> {
    let p: DeleteParams = decode(params)?;
    let engine = write_engine(p.folder.as_deref(), &p.path);
    let root = p.folder.as_deref().map(Path::new);
    let deleted = fs_delete_in(root, &engine, &p.path)
        .await
        .map_err(write_error)?;
    broadcast_fs_changed(
        &state.connections,
        &FsChangeNotification {
            path: deleted,
            kind: FsChangeKind::Deleted,
            old_path: None,
        },
    )
    .await;
    Ok(json!({}))
}

/// 写操作的权限引擎：folder 给了就取它（全局 + 该文件夹的 .wem 规则）；没给就取
/// 路径自己的父目录——与 GET /file 同一条（规则按绝对路径匹配，该目录的 .wem 规则
/// 照常生效）
fn write_engine(
    folder: Option<&str>,
    path: &str,
) -> tokio::sync::Mutex<wem_agent::agent::permission::PermissionEngine> {
    let dir = match folder {
        Some(folder) => PathBuf::from(folder),
        None => Path::new(path)
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default(),
    };
    tokio::sync::Mutex::new(engine_for(&dir))
}

/// 只读视图的失败 → 接口错误。「不存在」与「不许看」必须分开：前者客户端刷新
/// 列表，后者它得说清是权限门拒的（换路径没用）
fn view_error(error: FileReadError) -> AppError {
    match error {
        FileReadError::NotFound(message) => AppError::NotFound(message),
        FileReadError::Denied(message) => AppError::BadRequest(format!("路径不可读：{message}")),
        FileReadError::AlreadyExists(message) => AppError::BadRequest(message),
        FileReadError::BadRequest(message) => AppError::BadRequest(message),
        FileReadError::Internal(message) => AppError::Internal(message),
    }
}

/// 文件树写操作的失败 → 接口错误：撞名 / 越界 / 权限门走 -32602，父目录或源
/// 不存在走 -32001，回收站与直接删除都失败走 -32603
fn write_error(error: FileReadError) -> AppError {
    match error {
        FileReadError::NotFound(message) => AppError::NotFound(message),
        FileReadError::Denied(message) => AppError::BadRequest(format!("路径不可写：{message}")),
        FileReadError::AlreadyExists(message) | FileReadError::BadRequest(message) => {
            AppError::BadRequest(message)
        }
        FileReadError::Internal(message) => AppError::Internal(message),
    }
}

#[cfg(test)]
mod tests {
    use axum::extract::ws::Message;
    use serde_json::{Value, json};
    use tokio::sync::mpsc;

    use super::*;
    use crate::tests::{connection, ws_state};

    fn normalized(path: &Path) -> Value {
        json!(
            wem_layout::strip_verbatim(path)
                .to_string_lossy()
                .into_owned()
        )
    }

    async fn next_notification(outbox: &mut mpsc::Receiver<Message>) -> Value {
        let Message::Text(text) = outbox.recv().await.expect("应有一帧") else {
            panic!("应为文本帧");
        };
        serde_json::from_str(text.as_str()).expect("JSON 帧")
    }

    /// 写操作整条链：建 → 改名 → 删，每次成功都广播 fs.changed；撞名、父目录缺失、
    /// 越界、权限门各回对应的错误且不广播
    #[tokio::test]
    async fn fs_write_methods_return_paths_broadcast_changes_and_map_errors() {
        let home = tempfile::tempdir().expect("系统临时目录不可用");
        let state = ws_state(home.path());
        let (conn, mut outbox) = connection();
        state.connections.insert(1, conn.sink.clone());
        let work = home.path().join("work");
        std::fs::create_dir(&work).expect("建工作文件夹");
        let work = std::fs::canonicalize(&work).expect("规范化工作文件夹");
        let folder = work.to_string_lossy().into_owned();

        let src = work.join("src");
        let created = create(
            &json!({ "path": src.to_string_lossy(), "kind": "folder", "folder": folder }),
            &state,
        )
        .await
        .expect("建文件夹");
        assert_eq!(created, json!({ "path": normalized(&src) }));
        assert!(src.is_dir());
        let frame = next_notification(&mut outbox).await;
        assert_eq!(
            frame,
            json!({
                "jsonrpc": "2.0",
                "method": wem_protocol::wire::rpc::notifications::FS_CHANGED,
                "params": { "path": normalized(&src), "kind": "created" },
            })
        );

        let file = src.join("a.txt");
        let created = create(
            &json!({ "path": file.to_string_lossy(), "kind": "file", "folder": folder }),
            &state,
        )
        .await
        .expect("建文件");
        assert_eq!(created, json!({ "path": normalized(&file) }));
        assert!(file.is_file());
        assert_eq!(
            next_notification(&mut outbox).await["params"]["kind"],
            "created"
        );

        let clash = create(
            &json!({ "path": file.to_string_lossy(), "kind": "file", "folder": folder }),
            &state,
        )
        .await
        .expect_err("撞名");
        assert!(matches!(clash, AppError::BadRequest(_)), "{clash}");
        assert!(clash.to_string().contains("已经存在"), "{clash}");

        let missing = work.join("没有").join("x.txt");
        let error = create(
            &json!({ "path": missing.to_string_lossy(), "kind": "file", "folder": folder }),
            &state,
        )
        .await
        .expect_err("父目录缺失");
        assert!(matches!(error, AppError::NotFound(_)), "{error}");
        assert!(error.to_string().contains("没有"), "{error}");

        let outside = home.path().join("outside.txt");
        let error = rename(
            &json!({
                "path": file.to_string_lossy(),
                "new_path": outside.to_string_lossy(),
                "folder": folder,
            }),
            &state,
        )
        .await
        .expect_err("越界拒绝");
        assert!(matches!(error, AppError::BadRequest(_)), "{error}");
        assert!(error.to_string().contains("路径不可写"), "{error}");
        assert!(file.exists());

        let renamed = src.join("b.txt");
        let result = rename(
            &json!({
                "path": file.to_string_lossy(),
                "new_path": renamed.to_string_lossy(),
                "folder": folder,
            }),
            &state,
        )
        .await
        .expect("改名");
        assert_eq!(result, json!({ "path": normalized(&renamed) }));
        assert!(!file.exists() && renamed.is_file());
        let frame = next_notification(&mut outbox).await;
        assert_eq!(
            frame["params"],
            json!({
                "path": normalized(&renamed),
                "kind": "renamed",
                "old_path": normalized(&file),
            })
        );

        std::fs::create_dir_all(work.join(".wem")).unwrap();
        std::fs::write(
            work.join(".wem").join("permissions.json"),
            r#"{"deny": ["write_file"]}"#,
        )
        .unwrap();
        let denied = delete(
            &json!({ "path": renamed.to_string_lossy(), "folder": folder }),
            &state,
        )
        .await
        .expect_err("权限门拒绝删除");
        assert!(matches!(denied, AppError::BadRequest(_)), "{denied}");
        assert!(denied.to_string().contains("路径不可写"), "{denied}");
        assert!(renamed.exists(), "被拒时不删");
        std::fs::remove_file(work.join(".wem").join("permissions.json")).unwrap();

        let deleted = delete(
            &json!({ "path": renamed.to_string_lossy(), "folder": folder }),
            &state,
        )
        .await
        .expect("删除");
        assert_eq!(deleted, json!({}));
        assert!(!renamed.exists());
        let frame = next_notification(&mut outbox).await;
        assert_eq!(
            frame["params"],
            json!({ "path": normalized(&renamed), "kind": "deleted" })
        );
    }
}
