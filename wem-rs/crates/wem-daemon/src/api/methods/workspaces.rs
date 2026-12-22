//! workspaces.*：打开着的工作空间——打开、初始化、列出、关闭。
//!
//! 工作空间是一个文件夹加它的 .wem。先打开一个文件夹成为工作空间，拿到它的句柄，
//! documents.* / blocks.* / assets.* 都带着这个句柄。

use std::path::Path;
use std::sync::Arc;

use serde_json::Value;

use wem_protocol::wire::knowledge::{
    WorkspacesListResult, WorkspacesOpenParams, WorkspacesOpenResult,
};

use crate::api::error::AppError;
use crate::api::wire::reply::{decode, to_value};
use crate::knowledge::Knowledge;

/// workspaces.open：把一个文件夹打开成工作空间。它还不是工作空间时就地初始化
/// 再打开，一步到位——「打开项目就是打开笔记」，用户不该先知道「工作空间」
/// 这个词、更不该被要求先做一步初始化
pub(crate) async fn open(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: WorkspacesOpenParams = decode(params)?;
    let knowledge = knowledge.clone();
    let workspace =
        crate::api::blocking(move || knowledge.init(Path::new(&p.path)).map_err(AppError::from))
            .await?;
    to_value(WorkspacesOpenResult { workspace })
}

/// workspaces.list：打开着的工作空间，按文件夹路径排
pub(crate) async fn list(knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let knowledge = knowledge.clone();
    let workspaces = crate::api::blocking(move || Ok(knowledge.list())).await?;
    to_value(WorkspacesListResult { workspaces })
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

    #[tokio::test]
    async fn opening_a_folder_makes_it_a_workspace_and_workspaces_keep_to_themselves() {
        let home = tempfile::tempdir().unwrap();
        let first = home.path().join("甲");
        let second = home.path().join("乙");
        std::fs::create_dir_all(&first).unwrap();
        std::fs::create_dir_all(&second).unwrap();
        let knowledge = Knowledge::load(&home.path().join("workspaces.json"));
        assert!(knowledge.list().is_empty(), "还没打开任何工作空间");

        // 打开一个还没初始化的文件夹：就地初始化再打开，一步到位
        let opened = open(&json!({ "path": first }), &knowledge).await.unwrap();
        let first_id = opened["workspace"]["id"].as_str().unwrap().to_string();
        assert_eq!(opened["workspace"]["name"], "甲");
        assert!(first.join(".wem").join("index.sqlite").is_file());
        assert_eq!(
            std::fs::read_to_string(first.join(".wem").join(".gitignore")).unwrap(),
            "*\n",
            "自带一条星号的忽略规则"
        );
        // 同一个文件夹再打开，还是原来的句柄
        let again = open(&json!({ "path": first }), &knowledge).await.unwrap();
        assert_eq!(again["workspace"]["id"], opened["workspace"]["id"]);

        let other = open(&json!({ "path": second }), &knowledge).await.unwrap();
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
            let error = open(&json!({ "path": path }), &knowledge)
                .await
                .unwrap_err();
            assert!(matches!(error, AppError::BadRequest(_)), "{error}");
        }
    }
}
