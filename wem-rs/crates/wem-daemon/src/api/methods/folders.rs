//! folders.*：知识库里的文件夹——新建目录、删除空目录。

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::error::AppError;
use crate::api::wire::reply::decode;
use crate::knowledge::Knowledge;

#[derive(Deserialize)]
struct FolderParams {
    workspace: String,
    path: String,
}

/// folders.create：在工作空间根下建一个文件夹，多级路径的父目录一起建出来
pub(crate) async fn create(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: FolderParams = decode(params)?;
    let knowledge = knowledge.clone();
    crate::api::blocking(move || {
        knowledge
            .create_folder(&p.workspace, &p.path)
            .map_err(AppError::from)
    })
    .await?;
    Ok(json!({}))
}

/// folders.delete：删一个空文件夹；里面还有东西就拒绝，并点名有什么
pub(crate) async fn delete(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: FolderParams = decode(params)?;
    let knowledge = knowledge.clone();
    crate::api::blocking(move || {
        knowledge
            .delete_folder(&p.workspace, &p.path)
            .map_err(AppError::from)
    })
    .await?;
    Ok(json!({}))
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;
    use crate::api::methods::documents;
    use crate::tests::Fixture;

    async fn call_create(fixture: &Fixture, path: &str) -> Result<Value, AppError> {
        create(
            &fixture.with_workspace(json!({ "path": path })),
            &fixture.knowledge,
        )
        .await
    }

    async fn call_delete(fixture: &Fixture, path: &str) -> Result<Value, AppError> {
        delete(
            &fixture.with_workspace(json!({ "path": path })),
            &fixture.knowledge,
        )
        .await
    }

    #[tokio::test]
    async fn creating_a_folder_writes_the_directory_and_refuses_duplicates() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());

        let created = call_create(&fixture, "资料/读书").await.unwrap();
        assert_eq!(created, json!({}));
        assert!(root.path().join("资料/读书").is_dir());

        let again = call_create(&fixture, "资料/读书").await.unwrap_err();
        assert!(matches!(again, AppError::BadRequest(_)), "{again}");
        assert_eq!(again.to_string(), "文件夹 资料/读书 已经存在");

        let unknown = create(
            &json!({ "workspace": "s99", "path": "资料" }),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(unknown, AppError::NotFound(_)), "{unknown}");

        for path in [
            "",
            ".",
            "..",
            "../外面",
            ".wem",
            "资料/.隐藏",
            "a/./b",
            "写不进去\0的文件夹",
        ] {
            let error = call_create(&fixture, path).await.unwrap_err();
            assert!(matches!(error, AppError::BadRequest(_)), "{path}: {error}");
        }

        // 磁盘写不进去：名字超过文件系统的长度上限
        let too_long = "长".repeat(300);
        let failed = call_create(&fixture, &too_long).await.unwrap_err();
        assert!(matches!(failed, AppError::Internal(_)), "{failed}");
        assert!(failed.to_string().contains("建不了文件夹"), "{failed}");
    }

    #[tokio::test]
    async fn deleting_a_folder_removes_only_empty_ones_and_reports_why_not() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());

        call_create(&fixture, "空的").await.unwrap();
        let removed = call_delete(&fixture, "空的").await.unwrap();
        assert_eq!(removed, json!({}));
        assert!(!root.path().join("空的").exists());

        let missing = call_delete(&fixture, "空的").await.unwrap_err();
        assert!(matches!(missing, AppError::NotFound(_)), "{missing}");

        for title in ["一", "二", "三"] {
            documents::create(
                &fixture.with_workspace(json!({ "title": title, "folder": "资料" })),
                &fixture.knowledge,
            )
            .await
            .unwrap();
        }
        call_create(&fixture, "资料/子").await.unwrap();
        let not_empty = call_delete(&fixture, "资料").await.unwrap_err();
        assert!(matches!(not_empty, AppError::BadRequest(_)), "{not_empty}");
        assert_eq!(
            not_empty.to_string(),
            "文件夹 资料 里有 3 篇文档、1 个子文件夹，只能删空文件夹"
        );
        assert!(root.path().join("资料").is_dir(), "非空文件夹没删");

        for path in ["", ".", ".wem"] {
            let error = call_delete(&fixture, path).await.unwrap_err();
            assert!(matches!(error, AppError::BadRequest(_)), "{path}: {error}");
        }
        assert!(root.path().join(".wem").is_dir(), ".wem 留着");

        // 磁盘读不了：名字超过文件系统的长度上限
        let too_long = "长".repeat(300);
        let failed = call_delete(&fixture, &too_long).await.unwrap_err();
        assert!(matches!(failed, AppError::Internal(_)), "{failed}");
        assert!(failed.to_string().contains("读不了"), "{failed}");
    }

    #[tokio::test]
    async fn documents_list_returns_folders_including_empty_ones() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());

        call_create(&fixture, "资料/读书").await.unwrap();
        call_create(&fixture, "封面").await.unwrap();
        documents::create(
            &fixture.with_workspace(json!({ "title": "甲", "folder": "资料" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        std::fs::create_dir_all(root.path().join(".隐藏/里面")).unwrap();

        let listed = documents::list(&fixture.with_workspace(json!({})), &fixture.knowledge)
            .await
            .unwrap();
        assert_eq!(
            listed["folders"],
            json!([
                { "path": "封面" },
                { "path": "资料" },
                { "path": "资料/读书" },
            ]),
            "含空目录、按路径排、点开头的不列: {listed}"
        );
        assert_eq!(listed["documents"].as_array().unwrap().len(), 1);
        assert_eq!(listed["documents"][0]["path"], "资料/甲.wemd");
    }
}
