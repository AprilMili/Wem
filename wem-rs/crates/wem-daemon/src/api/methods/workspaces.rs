//! workspaces.*：工作空间——初始化、打开、列出打开着的，在一个文件夹里发现它们。
//!
//! 工作空间是一个文件夹加它的 .wem。先打开一个文件夹成为工作空间，拿到它的句柄，
//! documents.* / blocks.* / assets.* 都带着这个句柄。

use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use wem_protocol::wire::knowledge::{
    DiscoveredWorkspaceView, WorkspacesDiscoverParams, WorkspacesDiscoverResult,
    WorkspacesInitParams, WorkspacesInitResult, WorkspacesListResult, WorkspacesOpenParams,
    WorkspacesOpenResult,
};

use crate::api::error::AppError;
use crate::api::wire::reply::{decode, to_value};
use crate::knowledge::Knowledge;

/// 只带工作空间句柄的方法。
#[derive(Deserialize)]
struct WorkspaceHandleParams {
    workspace: String,
}

/// workspaces.init：在一个文件夹里建 .wem，把它初始化成工作空间，然后打开它。
/// 已经初始化过就直接打开，重复调用是安全的
pub(crate) async fn init(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: WorkspacesInitParams = decode(params)?;
    let knowledge = knowledge.clone();
    let workspace =
        crate::api::blocking(move || knowledge.init(Path::new(&p.path)).map_err(AppError::from))
            .await?;
    to_value(WorkspacesInitResult { workspace })
}

/// workspaces.open：打开一个已经初始化过的工作空间。没有 .wem 的文件夹回 -32004，
/// 打开不往文件夹里写任何东西
pub(crate) async fn open(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: WorkspacesOpenParams = decode(params)?;
    let knowledge = knowledge.clone();
    let workspace =
        crate::api::blocking(move || knowledge.open(Path::new(&p.path)).map_err(AppError::from))
            .await?;
    to_value(WorkspacesOpenResult { workspace })
}

/// workspaces.list：打开着的工作空间，按文件夹路径排
pub(crate) async fn list(knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    to_value(WorkspacesListResult {
        workspaces: knowledge.list(),
    })
}

/// workspaces.discover：在一个文件夹的树里找出全部带 .wem 的子文件夹，根自己不算，
/// 找到几个算几个，按路径排。只找，不打开它们
pub(crate) async fn discover(
    params: &Value,
    knowledge: &Arc<Knowledge>,
) -> Result<Value, AppError> {
    let p: WorkspacesDiscoverParams = decode(params)?;
    let knowledge = knowledge.clone();
    let found = crate::api::blocking(move || {
        knowledge
            .discover(Path::new(&p.path))
            .map_err(AppError::from)
    })
    .await?;
    to_value(WorkspacesDiscoverResult {
        workspaces: found
            .into_iter()
            .map(|found| DiscoveredWorkspaceView {
                path: found.path.to_string_lossy().into_owned(),
                name: found.name,
            })
            .collect(),
    })
}

/// workspaces.close：关掉一个打开着的工作空间——停监听、关索引、清单里同步去掉；
/// 句柄对不上回 -32001
pub(crate) async fn close(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: WorkspaceHandleParams = decode(params)?;
    let knowledge = knowledge.clone();
    crate::api::blocking(move || knowledge.close(&p.workspace).map_err(AppError::from)).await?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::documents;
    use super::*;

    /// 在指定的工作空间里建一篇文档。测多个工作空间时用，平时用 crate::tests::new_document
    async fn create_in(knowledge: &Arc<Knowledge>, workspace: &str, title: &str) -> Value {
        documents::create(
            &json!({ "workspace": workspace, "title": title }),
            knowledge,
        )
        .await
        .unwrap()
    }

    /// 初始化一个文件夹：在里面建 .wem 和索引，交回句柄。已经初始化过再初始化，交回同一个句柄
    #[tokio::test]
    async fn initializing_a_folder_makes_it_a_workspace() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("甲");
        std::fs::create_dir_all(&folder).unwrap();
        let knowledge = Knowledge::load(&home.path().join("workspaces.json"));

        let initialized = init(&json!({ "path": folder }), &knowledge).await.unwrap();
        assert_eq!(initialized["workspace"]["name"], "甲");
        assert!(folder.join(".wem").join("index.sqlite").is_file());
        assert_eq!(
            std::fs::read_to_string(folder.join(".wem").join(".gitignore")).unwrap(),
            "*\n",
            "自带一条星号的忽略规则"
        );
        let again = init(&json!({ "path": folder }), &knowledge).await.unwrap();
        assert_eq!(again, initialized, "重复初始化是安全的，交回同一个句柄");
    }

    /// 打开不往文件夹里写东西：没有 .wem 的文件夹回 -32004，一个文件也不多
    #[tokio::test]
    async fn opening_a_folder_that_is_not_a_workspace_writes_nothing() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("笔记");
        std::fs::create_dir_all(&folder).unwrap();
        let knowledge = Knowledge::load(&home.path().join("workspaces.json"));

        let error = open(&json!({ "path": folder }), &knowledge)
            .await
            .unwrap_err();
        assert!(matches!(error, AppError::NotInitialized(_)), "{error}");
        assert!(!folder.join(".wem").exists(), "打开不往文件夹里写东西");
        assert!(knowledge.list().is_empty());

        let initialized = init(&json!({ "path": folder }), &knowledge).await.unwrap();
        let opened = open(&json!({ "path": folder }), &knowledge).await.unwrap();
        assert_eq!(
            opened, initialized,
            "初始化过的文件夹才打得开，交回同一个句柄"
        );
    }

    #[tokio::test]
    async fn workspaces_keep_to_themselves() {
        let home = tempfile::tempdir().unwrap();
        let first = home.path().join("甲");
        let second = home.path().join("乙");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let knowledge = Knowledge::load(&home.path().join("workspaces.json"));
        assert!(knowledge.list().is_empty(), "还没打开任何工作空间");

        let opened = init(&json!({ "path": first }), &knowledge).await.unwrap();
        let first_id = opened["workspace"]["id"].as_str().unwrap().to_string();
        assert_eq!(opened["workspace"]["name"], "甲");
        assert!(first.join(".wem").join("index.sqlite").is_file());
        // 同一个文件夹再打开，还是原来的句柄
        let again = open(&json!({ "path": first }), &knowledge).await.unwrap();
        assert_eq!(again["workspace"]["id"], opened["workspace"]["id"]);

        let other = init(&json!({ "path": second }), &knowledge).await.unwrap();
        let second_id = other["workspace"]["id"].as_str().unwrap().to_string();
        assert_ne!(second_id, first_id, "两个工作空间两个句柄");
        let listed = list(&knowledge).await.unwrap();
        let roots: Vec<&str> = listed["workspaces"]
            .as_array()
            .unwrap()
            .iter()
            .map(|workspace| workspace["root"].as_str().unwrap())
            .collect();
        assert_eq!(roots.len(), 2);
        let mut sorted = roots.clone();
        sorted.sort_unstable();
        assert_eq!(roots, sorted, "按路径排");
        assert!(
            roots.iter().any(|root| root.ends_with("甲"))
                && roots.iter().any(|root| root.ends_with("乙")),
            "两个工作空间都在: {roots:?}"
        );

        // 各有各的文档：拿乙的句柄去开甲的文档，找不到
        let mine = create_in(&knowledge, &first_id, "甲的笔记").await;
        create_in(&knowledge, &second_id, "乙的笔记").await;
        for (workspace, expected) in [(&first_id, 1), (&second_id, 1)] {
            let listed = documents::list(&json!({ "workspace": workspace }), &knowledge)
                .await
                .unwrap();
            assert_eq!(
                listed["documents"].as_array().unwrap().len(),
                expected,
                "每个工作空间的清单各是各的"
            );
        }
        let wrong_workspace = documents::get(
            &json!({ "workspace": second_id, "doc_id": mine["document"]["id"] }),
            &knowledge,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(wrong_workspace, AppError::NotFound(_)),
            "{wrong_workspace}"
        );

        // 句柄不对：工作空间没有打开，或者已经被关掉
        let unknown = documents::list(&json!({ "workspace": "s99" }), &knowledge)
            .await
            .unwrap_err();
        assert!(matches!(unknown, AppError::NotFound(_)), "{unknown}");

        // 不存在的地方、不是一个文件夹的地方，都打不开
        for path in [
            home.path().join("没有这个"),
            home.path().join("workspaces.json"),
        ] {
            let init_error = init(&json!({ "path": path }), &knowledge)
                .await
                .unwrap_err();
            assert!(
                matches!(init_error, AppError::BadRequest(_)),
                "{init_error}"
            );
            let open_error = open(&json!({ "path": path }), &knowledge)
                .await
                .unwrap_err();
            assert!(
                matches!(open_error, AppError::BadRequest(_)),
                "{open_error}"
            );
        }
    }

    /// 在一个文件夹的树里找知识库：子文件夹、再下一层都算，根自己不算；
    /// 点开头的和 node_modules 里的不算。只找，不打开
    #[tokio::test]
    async fn discover_finds_every_workspace_under_the_folder() {
        let home = tempfile::tempdir().unwrap();
        let workbench = home.path().join("工作台");
        for workspace in [
            workbench.clone(),
            workbench.join("笔记"),
            workbench.join("笔记").join("项目"),
            workbench.join("node_modules").join("包"),
            workbench.join(".隐藏"),
        ] {
            std::fs::create_dir_all(workspace.join(".wem")).unwrap();
        }
        let knowledge = Knowledge::load(&home.path().join("workspaces.json"));

        let found = discover(&json!({ "path": workbench }), &knowledge)
            .await
            .unwrap();
        let found = found["workspaces"].as_array().unwrap();
        let names: Vec<&str> = found
            .iter()
            .map(|workspace| workspace["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec!["笔记", "项目"],
            "找到两个，按路径排；根自己、node_modules 和点开头的不列"
        );
        assert!(
            found.iter().all(|workspace| workspace["path"]
                .as_str()
                .is_some_and(|path| path.ends_with(workspace["name"].as_str().unwrap()))),
            "路径给到界面直接能打开: {found:?}"
        );
        assert!(knowledge.list().is_empty(), "发现只找，不打开它们");

        // 只有根自己带着 .wem：一个都不算
        let only_root = home.path().join("只有根");
        std::fs::create_dir_all(only_root.join(".wem")).unwrap();
        let none_in_root = discover(&json!({ "path": only_root }), &knowledge)
            .await
            .unwrap();
        assert_eq!(
            none_in_root["workspaces"],
            json!([]),
            "根本身不算知识库: {none_in_root}"
        );

        // 一个知识库都没有的文件夹：交回空的
        let empty = home.path().join("空文件夹");
        std::fs::create_dir_all(&empty).unwrap();
        let none = discover(&json!({ "path": empty }), &knowledge)
            .await
            .unwrap();
        assert_eq!(none["workspaces"], json!([]));

        // 不存在的地方：参数不对
        let error = discover(&json!({ "path": home.path().join("没有这个") }), &knowledge)
            .await
            .unwrap_err();
        assert!(matches!(error, AppError::BadRequest(_)), "{error}");
    }

    /// 关闭一个工作空间：列表里不再有它，再关一次回找不到
    #[tokio::test]
    async fn closing_a_workspace_removes_it_and_a_second_close_is_not_found() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("甲");
        std::fs::create_dir_all(&folder).unwrap();
        let knowledge = Knowledge::load(&home.path().join("workspaces.json"));
        let opened = init(&json!({ "path": folder }), &knowledge).await.unwrap();
        let handle = opened["workspace"]["id"].as_str().unwrap().to_string();

        let closed = close(&json!({ "workspace": handle }), &knowledge)
            .await
            .unwrap();
        assert_eq!(closed, json!({}));
        let listed = list(&knowledge).await.unwrap();
        assert!(
            listed["workspaces"].as_array().unwrap().is_empty(),
            "关闭后列表里没有它: {listed}"
        );

        let again = close(&json!({ "workspace": handle }), &knowledge)
            .await
            .unwrap_err();
        assert!(matches!(again, AppError::NotFound(_)), "{again}");
    }
}
