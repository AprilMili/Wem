//! documents.*：文档——工作空间里的列出、打开、新建、改标题；不在任何知识库里的单文件
//! 文档按路径打开和保存；把单文件收进工作空间。
//!
//! 一篇文档是一棵块树。打开它拿整棵树；每个改动做完，把新的树和新的版本号一起
//! 交回来，调用方不用自己算改动落在了哪里。
//!
//! 改动的请求都可以带 version，是调用方读到的版本。带了，而文档此后被别人改过，
//! 请求就被拒绝。人的操作按锚点生效，不带它；AI 的操作应该带。

use std::path::Path;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use wem_protocol::wire::knowledge::{
    DocumentList, DocumentsCollectParams, DocumentsOpenFileParams, DocumentsSaveFileParams,
    FolderSummary,
};

use crate::api::error::AppError;
use crate::api::wire::projection::{inbound, outbound};
use crate::api::wire::reply::{decode, to_value};
use crate::knowledge::Knowledge;

/// 只带工作空间句柄的方法。
#[derive(Deserialize)]
struct WorkspaceParams {
    workspace: String,
}

#[derive(Deserialize)]
struct DocParams {
    workspace: String,
    doc_id: String,
}

#[derive(Deserialize)]
struct CreateDocumentParams {
    workspace: String,
    title: String,
    /// 放进哪个文件夹，相对工作空间根。不给就是根。
    #[serde(default)]
    folder: String,
}

#[derive(Deserialize)]
struct RenameDocumentParams {
    workspace: String,
    doc_id: String,
    title: String,
    #[serde(default)]
    version: Option<String>,
    /// 移到哪个文件夹，相对工作空间根；空串是根。不给就留在原文件夹。
    #[serde(default)]
    folder: Option<String>,
}

pub(crate) async fn list(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: WorkspaceParams = decode(params)?;
    let knowledge = knowledge.clone();
    let (documents, folders) = crate::api::blocking(move || {
        let documents = knowledge
            .list_documents(&p.workspace)
            .map_err(AppError::from)?;
        let folders = knowledge
            .list_folders(&p.workspace)
            .map_err(AppError::from)?;
        Ok::<_, AppError>((documents, folders))
    })
    .await?;
    to_value(DocumentList {
        documents: documents
            .into_iter()
            .map(outbound::document_summary_view)
            .collect(),
        folders: folders
            .into_iter()
            .map(|path| FolderSummary { path })
            .collect(),
    })
}

/// documents.get：打开一篇文档，拿整棵树和它此刻的版本号
pub(crate) async fn get(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: DocParams = decode(params)?;
    let knowledge = knowledge.clone();
    let snapshot = crate::api::blocking(move || {
        knowledge
            .document(&p.workspace, &p.doc_id)
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::document_snapshot_view(snapshot))
}

/// documents.open_file：打开一篇不在知识库里的文档（按路径，不查索引）
pub(crate) async fn open_file(
    params: &Value,
    knowledge: &Arc<Knowledge>,
) -> Result<Value, AppError> {
    let p: DocumentsOpenFileParams = decode(params)?;
    let knowledge = knowledge.clone();
    let snapshot = crate::api::blocking(move || {
        knowledge
            .open_file(Path::new(&p.path))
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::document_snapshot_view(snapshot))
}

/// documents.save_file：把一篇不在知识库里的文档写回原文件。version 必带：文件此后
/// 被别人改过就拒绝，文件不动
pub(crate) async fn save_file(
    params: &Value,
    knowledge: &Arc<Knowledge>,
) -> Result<Value, AppError> {
    let p: DocumentsSaveFileParams = decode(params)?;
    let document =
        inbound::doc_tree(p.document).map_err(|error| AppError::BadRequest(error.to_string()))?;
    let knowledge = knowledge.clone();
    let snapshot = crate::api::blocking(move || {
        knowledge
            .save_file(Path::new(&p.path), document, &p.version)
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::document_snapshot_view(snapshot))
}

/// documents.collect：把一篇不在知识库里的文档移进工作空间的一个文件夹，扫一遍收进索引，
/// 交回收录之后的这一篇
pub(crate) async fn collect(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: DocumentsCollectParams = decode(params)?;
    let knowledge = knowledge.clone();
    let snapshot = crate::api::blocking(move || {
        knowledge
            .collect_document(&p.workspace, &p.folder, Path::new(&p.path))
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::document_snapshot_view(snapshot))
}

/// documents.create：新建一篇文档，文件名用标题
pub(crate) async fn create(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: CreateDocumentParams = decode(params)?;
    let knowledge = knowledge.clone();
    let snapshot = crate::api::blocking(move || {
        knowledge
            .create_document(&p.workspace, &p.folder, &p.title)
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::document_snapshot_view(snapshot))
}

/// documents.rename：改标题，文件名跟着走；带 folder 时把文档挪进那个已经存在的
/// 文件夹，文档 ID 不变
pub(crate) async fn rename(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: RenameDocumentParams = decode(params)?;
    let knowledge = knowledge.clone();
    let snapshot = crate::api::blocking(move || {
        knowledge
            .rename_document(
                &p.workspace,
                &p.doc_id,
                p.version.as_deref(),
                &p.title,
                p.folder.as_deref(),
            )
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::document_snapshot_view(snapshot))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;
    use wem_knowledge::wemd::{Package, parse};

    use super::*;
    use crate::api::methods::{blocks, folders};
    use crate::knowledge::KnowledgeEvent;
    use crate::tests::{Fixture, insert_block, new_document, paragraph};

    #[tokio::test]
    async fn a_new_document_can_be_opened_and_listed() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());

        let created = new_document(&fixture, "第一篇").await;
        assert_eq!(created["document"]["title"], "第一篇");
        assert_eq!(created["document"]["children"], json!([]));
        assert!(created["version"].as_str().is_some_and(|v| !v.is_empty()));
        assert!(root.path().join("第一篇.wemd").exists(), "文件名用标题");

        let doc_id = created["document"]["id"].as_str().unwrap();
        let opened = get(
            &fixture.with_workspace(json!({ "doc_id": doc_id })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(opened, created, "打开拿到的就是刚建的那一版");

        let listed = list(&fixture.with_workspace(json!({})), &fixture.knowledge)
            .await
            .unwrap();
        assert_eq!(
            listed["documents"],
            json!([{
                "doc_id": doc_id,
                "title": "第一篇",
                "folder": "",
                "path": "第一篇.wemd",
            }])
        );
    }

    #[tokio::test]
    async fn errors_say_what_was_wrong() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "笔记").await;
        let doc_id = doc["document"]["id"].as_str().unwrap();

        let unknown = get(
            &fixture.with_workspace(json!({ "doc_id": "没有这篇" })),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(unknown, AppError::NotFound(_)), "{unknown}");

        let no_anchor = blocks::insert(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "block": paragraph("p1", "一"),
                "at": { "after": "没有这个块" },
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(no_anchor, AppError::BadRequest(_)), "{no_anchor}");

        // 段落不能装子块
        let bad_nesting = blocks::insert(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "block": {
                    "id": "p1",
                    "type": "paragraph",
                    "children": [paragraph("p2", "二")],
                },
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(bad_nesting, AppError::BadRequest(_)),
            "{bad_nesting}"
        );
        assert_eq!(
            get(
                &fixture.with_workspace(json!({ "doc_id": doc_id })),
                &fixture.knowledge
            )
            .await
            .unwrap(),
            doc,
            "不合法的改动没有落下"
        );

        let bad_folder = create(
            &fixture.with_workspace(json!({ "title": "甲", "folder": ".." })),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(bad_folder, AppError::BadRequest(_)),
            "{bad_folder}"
        );
    }

    #[tokio::test]
    async fn every_change_is_announced() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let mut events = fixture.knowledge.subscribe();

        let doc = new_document(&fixture, "甲").await;
        let doc_id = doc["document"]["id"].as_str().unwrap();
        rename(
            &fixture.with_workspace(json!({ "doc_id": doc_id, "title": "乙" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        insert_block(&fixture, &doc, paragraph("p1", "一"), json!({})).await;

        let mut announced = Vec::new();
        while let Ok(event) = events.try_recv() {
            announced.push(event);
        }
        let changed = announced
            .iter()
            .filter(|event| matches!(event, KnowledgeEvent::Changed { .. }))
            .count();
        assert_eq!(changed, 3, "新建、改名、插入各一条");
    }

    /// 带 folder 的改名是换文件夹：目标文件夹必须已有，标题不变时文件名只换目录；
    /// 清单和索引立刻指向新位置，并广播一条 Changed；不给 folder 就留在原文件夹
    #[tokio::test]
    async fn a_document_can_be_moved_into_an_existing_folder() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        folders::create(
            &fixture.with_workspace(json!({ "path": "资料/读书" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        let doc = new_document(&fixture, "笔记").await;
        let doc_id = doc["document"]["id"].as_str().unwrap().to_string();
        let mut events = fixture.knowledge.subscribe();

        let moved = rename(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "title": "笔记",
                "folder": "资料/读书",
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(moved, doc, "标题没变，交回的还是那一版");
        assert!(root.path().join("资料/读书/笔记.wemd").is_file());
        assert!(!root.path().join("笔记.wemd").exists(), "旧文件挪走了");
        let listed = list(&fixture.with_workspace(json!({})), &fixture.knowledge)
            .await
            .unwrap();
        assert_eq!(
            listed["documents"],
            json!([{
                "doc_id": doc_id,
                "title": "笔记",
                "folder": "资料/读书",
                "path": "资料/读书/笔记.wemd",
            }])
        );
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("移动文档要发变更通知")
            .unwrap();
        assert!(
            matches!(event, KnowledgeEvent::Changed { ref workspace, doc_id: ref moved_id }
                if workspace == &fixture.workspace && moved_id == &doc_id),
            "{event:?}"
        );

        // 空串是根
        let home = rename(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "title": "笔记",
                "folder": "",
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(home, doc);
        assert!(root.path().join("笔记.wemd").is_file());
        assert_eq!(
            list(&fixture.with_workspace(json!({})), &fixture.knowledge)
                .await
                .unwrap()["documents"][0]["path"],
            "笔记.wemd"
        );

        // 不带 folder 的老调用：留在原文件夹，只改标题
        let renamed = rename(
            &fixture.with_workspace(json!({ "doc_id": doc_id, "title": "笔记二" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(renamed["document"]["title"], "笔记二");
        assert!(root.path().join("笔记二.wemd").is_file());
    }

    /// 换文件夹被拒的几种：版本旧回 -32002，目标文件夹不存在回 -32001，路径不合法和
    /// 撞名回 -32602；被拒时源文件不动，不替用户建文件夹，也不自动加 (2)
    #[tokio::test]
    async fn moving_a_document_refuses_bad_targets_and_leaves_the_file_alone() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        folders::create(
            &fixture.with_workspace(json!({ "path": "资料" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        let doc = new_document(&fixture, "笔记").await;
        let doc_id = doc["document"]["id"].as_str().unwrap().to_string();
        let before = std::fs::read(root.path().join("笔记.wemd")).unwrap();

        let stale = rename(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "title": "笔记",
                "version": "旧版本",
                "folder": "资料",
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(stale, AppError::VersionConflict(_)), "{stale}");
        assert_eq!(stale.to_string(), format!("文档 {doc_id} 有了新版本"));
        assert!(root.path().join("笔记.wemd").is_file());

        let missing = rename(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "title": "笔记",
                "folder": "没有这个文件夹",
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(missing, AppError::NotFound(_)), "{missing}");
        assert!(missing.to_string().contains("没有这个文件夹"), "{missing}");
        assert!(
            !root.path().join("没有这个文件夹").exists(),
            "不替用户建文件夹"
        );

        for bad in ["..", ".", ".隐藏", "资料/./读书"] {
            let error = rename(
                &fixture.with_workspace(json!({
                    "doc_id": doc_id,
                    "title": "笔记",
                    "folder": bad,
                })),
                &fixture.knowledge,
            )
            .await
            .unwrap_err();
            assert!(matches!(error, AppError::BadRequest(_)), "{bad}: {error}");
        }

        // 目标里已经有同名的另一篇：拒绝、不自动加 (2)，源和目标都不动
        let other = create(
            &fixture.with_workspace(json!({ "title": "笔记", "folder": "资料" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_ne!(other["document"]["id"], doc_id.as_str());
        let taken = rename(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "title": "笔记",
                "folder": "资料",
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(taken, AppError::BadRequest(_)), "{taken}");
        assert_eq!(taken.to_string(), "文件夹 资料 里已经有同名的文档了");
        assert!(
            !root.path().join("资料/笔记 (2).wemd").exists(),
            "不自动加 (2)"
        );
        assert_eq!(
            std::fs::read(root.path().join("笔记.wemd")).unwrap(),
            before,
            "被拒的移动没碰源文件"
        );
        let listed = list(&fixture.with_workspace(json!({})), &fixture.knowledge)
            .await
            .unwrap();
        assert_eq!(
            listed["documents"],
            json!([
                { "doc_id": doc_id, "title": "笔记", "folder": "", "path": "笔记.wemd" },
                { "doc_id": other["document"]["id"], "title": "笔记", "folder": "资料", "path": "资料/笔记.wemd" },
            ])
        );
    }

    #[tokio::test]
    async fn a_file_changed_on_disk_is_picked_up_by_a_rescan() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "原来的标题").await;
        let doc_id = doc["document"]["id"].as_str().unwrap();
        let mut events = fixture.knowledge.subscribe();

        // 别的工具直接改了磁盘上的文件
        let path = root.path().join("原来的标题.wemd");
        let mut package = Package::open(&path).unwrap();
        package.doc.title = "在磁盘上改过的标题".to_string();
        package.save(&path).unwrap();

        fixture.knowledge.rescan(&fixture.workspace);
        let opened = get(
            &fixture.with_workspace(json!({ "doc_id": doc_id })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(opened["document"]["title"], "在磁盘上改过的标题");
        // 盘上改动可能先被后台监听扫掉：rescan 自己就不再报变更，订阅者照样该收到
        // 一条 Changed。两种来源都算数，等到一条为止，不赌它同步到账
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("五秒内应该收到变更通知");
        assert!(
            matches!(event, Ok(KnowledgeEvent::Changed { .. })),
            "{event:?}"
        );
    }

    #[tokio::test]
    async fn the_watcher_reports_an_external_change_within_a_second() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "原来的标题").await;
        let mut events = fixture.knowledge.subscribe();
        // 订阅在新建之后：只收得到之后发生的事

        let path = root.path().join("原来的标题.wemd");
        let mut package = Package::open(&path).unwrap();
        package.doc.title = "在磁盘上改过的标题，长了一些".to_string();
        package.save(&path).unwrap();

        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("五秒内应该收到变更通知")
            .unwrap();
        match &event {
            KnowledgeEvent::Changed { workspace, doc_id } => {
                assert_eq!(workspace, &fixture.workspace);
                assert_eq!(doc_id, doc["document"]["id"].as_str().unwrap());
            }
            other => panic!("应该是一条变更通知: {other:?}"),
        }
    }

    /// 一个不在任何知识库里的 .wemd：写进它自己那个文件夹，不碰任何工作空间
    fn loose_package(dir: &std::path::Path, name: &str, content: &str) -> std::path::PathBuf {
        let text = format!(
            "{{\"id\":\"d9\",\"type\":\"doc\",\"title\":\"草稿\",\"children\":[\n  {{\"id\":\"p1\",\"type\":\"paragraph\",\"content\":{}}}\n]}}",
            serde_json::to_string(content).unwrap()
        );
        let path = dir.join(name);
        Package::new(parse(&text).unwrap()).save(&path).unwrap();
        path
    }

    /// 一个给定文档 ID 与块 ID 的散装包：造冲突和重名用
    fn loose_package_with(
        dir: &std::path::Path,
        name: &str,
        doc_id: &str,
        block_id: &str,
        content: &str,
    ) -> std::path::PathBuf {
        let text = format!(
            "{{\"id\":\"{doc_id}\",\"type\":\"doc\",\"title\":\"草稿\",\"children\":[\n  {{\"id\":\"{block_id}\",\"type\":\"paragraph\",\"content\":{}}}\n]}}",
            serde_json::to_string(content).unwrap()
        );
        let path = dir.join(name);
        Package::new(parse(&text).unwrap()).save(&path).unwrap();
        path
    }

    /// 按路径打开一篇不在知识库里的文档，改完存回原文件；版本旧了拒绝，别处改过撞冲突
    #[tokio::test]
    async fn a_file_outside_any_workspace_can_be_opened_and_saved_back() {
        let home = tempfile::tempdir().unwrap();
        let loose = tempfile::tempdir().unwrap();
        let path = loose_package(loose.path(), "随便叫什么.wemd", "原来的一段");
        let knowledge = Knowledge::load(&home.path().join("workspaces.json"));

        let opened = open_file(&json!({ "path": path }), &knowledge)
            .await
            .unwrap();
        assert_eq!(opened["document"]["id"], "d9");
        assert_eq!(opened["document"]["children"][0]["content"], "原来的一段");
        let first = opened["version"].as_str().unwrap().to_string();

        let mut tree = opened["document"].clone();
        tree["title"] = json!("定稿");
        tree["children"][0]["content"] = json!("改过的一段");
        let saved = save_file(
            &json!({ "path": path, "document": tree, "version": first }),
            &knowledge,
        )
        .await
        .unwrap();
        assert_eq!(saved["document"]["title"], "定稿");
        assert_ne!(saved["version"], opened["version"], "内容变了版本跟着变");
        assert_eq!(
            open_file(&json!({ "path": path }), &knowledge)
                .await
                .unwrap(),
            saved,
            "重开拿到的就是存下的那一版"
        );

        // 还拿着第一版的版本号来存：拒绝，文件停在第二次存下的样子
        let mut stale = saved["document"].clone();
        stale["children"][0]["content"] = json!("过期的改动");
        let error = save_file(
            &json!({ "path": path, "document": stale, "version": first }),
            &knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AppError::VersionConflict(_)), "{error}");
        assert_eq!(
            error.to_string(),
            format!("文件 {} 在你读过之后被改过", path.display()),
            "单文件的冲突文案点名文件路径"
        );
        assert_eq!(
            open_file(&json!({ "path": path }), &knowledge)
                .await
                .unwrap(),
            saved
        );

        // 别的工具直接改了文件，再拿读到的版本号来存：撞冲突，文件不动
        let mut outside = Package::open(&path).unwrap();
        outside.doc.title = "别处改的".to_string();
        outside.save(&path).unwrap();
        let on_disk = open_file(&json!({ "path": path }), &knowledge)
            .await
            .unwrap();
        let mut mine = saved["document"].clone();
        mine["children"][0]["content"] = json!("我改的");
        let error = save_file(
            &json!({
                "path": path,
                "document": mine,
                "version": saved["version"],
            }),
            &knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AppError::VersionConflict(_)), "{error}");
        assert_eq!(
            open_file(&json!({ "path": path }), &knowledge)
                .await
                .unwrap(),
            on_disk
        );
    }

    #[tokio::test]
    async fn bad_single_file_requests_say_what_is_wrong() {
        let home = tempfile::tempdir().unwrap();
        let loose = tempfile::tempdir().unwrap();
        let path = loose_package(loose.path(), "草稿.wemd", "一段");
        let knowledge = Knowledge::load(&home.path().join("workspaces.json"));
        let opened = open_file(&json!({ "path": path }), &knowledge)
            .await
            .unwrap();

        let missing = open_file(
            &json!({ "path": loose.path().join("没有.wemd") }),
            &knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(missing, AppError::NotFound(_)), "{missing}");

        // 段落里塞子块：规则不答应，回参数不对，文件不动
        let mut nested = opened["document"].clone();
        nested["children"][0]["children"] =
            json!([{ "id": "p2", "type": "paragraph", "content": "塞进来的" }]);
        let error = save_file(
            &json!({ "path": path, "document": nested, "version": opened["version"] }),
            &knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AppError::BadRequest(_)), "{error}");

        // 根的类型不是文档
        let mut wrong_root = opened["document"].clone();
        wrong_root["type"] = json!("paragraph");
        let error = save_file(
            &json!({ "path": path, "document": wrong_root, "version": opened["version"] }),
            &knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AppError::BadRequest(_)), "{error}");

        assert_eq!(
            open_file(&json!({ "path": path }), &knowledge)
                .await
                .unwrap(),
            opened,
            "被拒绝的保存没碰文件"
        );
    }

    /// 收录：把单文件移进工作空间的文件夹，返回时索引已经收进来，清单和搜索立刻能用
    #[tokio::test]
    async fn collecting_a_file_puts_it_into_the_workspace_and_the_index() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let mut events = fixture.knowledge.subscribe();
        let loose = tempfile::tempdir().unwrap();
        let source = loose_package(loose.path(), "随便叫什么.wemd", "收录进来的这一段话");

        let collected = collect(
            &json!({ "workspace": fixture.workspace, "folder": "资料", "path": source }),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(collected["document"]["id"], "d9");
        assert!(!source.exists(), "源文件移走了");
        assert!(
            root.path().join("资料").join("草稿.wemd").is_file(),
            "放进目标文件夹，文件名按标题"
        );

        let listed = list(&fixture.with_workspace(json!({})), &fixture.knowledge)
            .await
            .unwrap();
        assert_eq!(
            listed["documents"],
            json!([{ "doc_id": "d9", "title": "草稿", "folder": "资料", "path": "资料/草稿.wemd" }]),
            "收录返回时清单里已经有它"
        );
        let hits = blocks::search(
            &fixture.with_workspace(json!({ "query": "收录" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(hits["hits"][0]["doc_id"], "d9", "搜索立刻搜得到: {hits}");
        let opened = get(
            &fixture.with_workspace(json!({ "doc_id": "d9" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(opened, collected, "打开拿到的和收录交回的是同一版");

        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("收录进索引要发变更通知")
            .unwrap();
        assert!(
            matches!(event, KnowledgeEvent::Changed { ref workspace, ref doc_id } if workspace == &fixture.workspace && doc_id == "d9"),
            "{event:?}"
        );
    }

    /// 收录失败时源文件留在原处：句柄不对、目标文件夹不合法、源文件不在
    #[tokio::test]
    async fn collecting_refuses_bad_inputs_and_leaves_the_source_alone() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let loose = tempfile::tempdir().unwrap();
        let source = loose_package(loose.path(), "草稿.wemd", "一段");

        let bad_handle = collect(
            &json!({ "workspace": "s99", "folder": "资料", "path": source }),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(bad_handle, AppError::NotFound(_)), "{bad_handle}");
        assert!(source.is_file(), "句柄不对，源文件不动");

        let bad_folder = collect(
            &json!({ "workspace": fixture.workspace, "folder": "..", "path": source }),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(bad_folder, AppError::BadRequest(_)),
            "{bad_folder}"
        );
        assert!(source.is_file(), "目标文件夹不合法，源文件不动");

        let missing = collect(
            &json!({ "workspace": fixture.workspace, "path": loose.path().join("没有.wemd") }),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(missing, AppError::NotFound(_)), "{missing}");
        let listed = list(&fixture.with_workspace(json!({})), &fixture.knowledge)
            .await
            .unwrap();
        assert_eq!(listed["documents"], json!([]), "失败的收录什么都没留下");
    }

    /// 在 Wem 外面把一个文档文件挪进工作空间：监听扫到，进索引，清单里能看到
    #[tokio::test]
    async fn a_file_moved_into_the_workspace_is_picked_up_by_the_watcher() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let mut events = fixture.knowledge.subscribe();
        // 打开时的扫描不为空索引发事件

        let outside = tempfile::tempdir().unwrap();
        let source = loose_package(outside.path(), "外面写的.wemd", "挪进来的这一段");
        std::fs::rename(&source, root.path().join("外面写的.wemd")).unwrap();

        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("五秒内应该收到变更通知")
            .unwrap();
        match &event {
            KnowledgeEvent::Changed { workspace, doc_id } => {
                assert_eq!(workspace, &fixture.workspace);
                assert_eq!(doc_id, "d9");
            }
            other => panic!("应该是一条变更通知: {other:?}"),
        }
        let listed = list(&fixture.with_workspace(json!({})), &fixture.knowledge)
            .await
            .unwrap();
        assert_eq!(listed["documents"][0]["doc_id"], "d9", "{listed}");
        let opened = get(
            &fixture.with_workspace(json!({ "doc_id": "d9" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(
            opened["document"]["children"][0]["content"],
            "挪进来的这一段"
        );
    }

    /// 知识库里的文档不归单文件接口管：打开和保存都在原位拒，走文档接口（documents.get）照常
    #[tokio::test]
    async fn single_file_interfaces_refuse_documents_inside_an_open_workspace() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "笔记").await;
        let doc_id = doc["document"]["id"].as_str().unwrap().to_string();
        let path = root.path().join("笔记.wemd");
        assert!(path.is_file(), "新文档落在工作空间里");

        let opened = open_file(&json!({ "path": path }), &fixture.knowledge)
            .await
            .unwrap_err();
        assert!(
            matches!(opened, AppError::BadRequest(ref message) if message.contains("知识库")),
            "{opened}"
        );

        let through_api = get(
            &fixture.with_workspace(json!({ "doc_id": doc_id })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        let saved = save_file(
            &json!({
                "path": path,
                "document": through_api["document"],
                "version": through_api["version"],
            }),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(saved, AppError::BadRequest(_)), "{saved}");
        assert_eq!(
            get(
                &fixture.with_workspace(json!({ "doc_id": doc_id })),
                &fixture.knowledge
            )
            .await
            .unwrap(),
            doc,
            "被拒的单文件保存没碰库里的文档"
        );
    }

    /// 单文件保存必须带版本号；同一版本的两次并发保存只成一次，另一次撞 -32002
    #[tokio::test]
    async fn saving_a_single_file_needs_the_version_and_a_stale_one_conflicts() {
        let home = tempfile::tempdir().unwrap();
        let loose = tempfile::tempdir().unwrap();
        let path = loose_package(loose.path(), "草稿.wemd", "原来的一段");
        let knowledge = Knowledge::load(&home.path().join("workspaces.json"));
        let opened = open_file(&json!({ "path": path }), &knowledge)
            .await
            .unwrap();
        let version = opened["version"].as_str().unwrap().to_string();

        // 不带版本号：参数不对（版本必填），文件不动
        let mut without_version = opened["document"].clone();
        without_version["children"][0]["content"] = json!("不带版本改的");
        let missing = save_file(
            &json!({ "path": path, "document": without_version }),
            &knowledge,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(missing, AppError::BadRequest(ref message) if message.contains("version")),
            "{missing}"
        );
        assert_eq!(
            open_file(&json!({ "path": path }), &knowledge)
                .await
                .unwrap(),
            opened,
            "被拒的保存没碰文件"
        );

        // 手里都拿着同一个版本号的两次并发保存：一次成，一次撞冲突
        let mut first = opened["document"].clone();
        first["children"][0]["content"] = json!("甲改的");
        let mut second = opened["document"].clone();
        second["children"][0]["content"] = json!("乙改的");
        let params_one = json!({ "path": path, "document": first, "version": version });
        let params_two = json!({ "path": path, "document": second, "version": version });
        let (one, two) = tokio::join!(
            save_file(&params_one, &knowledge),
            save_file(&params_two, &knowledge),
        );
        let results = [one, two];
        assert_eq!(
            results.iter().filter(|result| result.is_ok()).count(),
            1,
            "同一版本的两次并发保存只能成一次"
        );
        let stale = results
            .into_iter()
            .find_map(|result| result.err())
            .expect("另一次撞版本冲突");
        assert!(
            matches!(stale, AppError::VersionConflict(_)),
            "输的那次报版本冲突: {stale}"
        );
        assert_eq!(
            stale.to_string(),
            format!("文件 {} 在你读过之后被改过", path.display()),
            "单文件的冲突文案点名文件路径"
        );
        let on_disk = open_file(&json!({ "path": path }), &knowledge)
            .await
            .unwrap();
        let content = on_disk["document"]["children"][0]["content"]
            .as_str()
            .unwrap();
        assert!(
            content == "甲改的" || content == "乙改的",
            "盘上是赢了那一份: {content}"
        );
    }

    /// 收录的单文件已经落在某个打开着的知识库根里：拒，文件留在原处
    #[tokio::test]
    async fn collecting_refuses_a_file_that_is_already_inside_a_knowledge_base() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "笔记").await;
        let doc_id = doc["document"]["id"].as_str().unwrap().to_string();
        let path = root.path().join("笔记.wemd");

        let error = collect(
            &json!({ "workspace": fixture.workspace, "folder": "资料", "path": path }),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(error, AppError::BadRequest(ref message) if message.contains("已经在知识库")),
            "{error}"
        );
        assert!(path.is_file(), "源文件留在原处");
        let listed = list(&fixture.with_workspace(json!({})), &fixture.knowledge)
            .await
            .unwrap();
        assert_eq!(
            listed["documents"],
            json!([{ "doc_id": doc_id, "title": "笔记", "folder": "", "path": "笔记.wemd" }]),
            "库里那一篇原样留着"
        );
    }

    /// 收录在搬之前就查完：块 ID 撞了索引、同一篇已经收过，源文件都不动
    #[tokio::test]
    async fn collecting_refuses_conflicts_and_repeats_before_moving_the_file() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "笔记").await;
        // 库里这篇占着块 ID p1
        insert_block(&fixture, &doc, paragraph("p1", "占着的段落"), json!({})).await;

        let loose = tempfile::tempdir().unwrap();
        let conflicting = loose_package_with(loose.path(), "撞了.wemd", "d9", "p1", "撞 ID 的一段");
        let error = collect(
            &json!({ "workspace": fixture.workspace, "folder": "资料", "path": conflicting }),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(error, AppError::BadRequest(ref message)
                if message.contains("p1") && message.contains("笔记.wemd")),
            "拒的时候点名撞的块和占着它的那篇: {error}"
        );
        assert!(conflicting.is_file(), "被拒的收录不动源文件");
        assert!(!root.path().join("资料").exists(), "目标文件夹都没建");

        // 收一篇不撞的：进索引
        let good = loose_package_with(
            loose.path(),
            "好的一篇.wemd",
            "d8",
            "d8-p",
            "收进来的这一段",
        );
        let collected = collect(
            &json!({ "workspace": fixture.workspace, "folder": "资料", "path": good }),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(collected["document"]["id"], "d8");

        // 同一篇再从别处收一次：已经在库里了，不搬
        let again_dir = tempfile::tempdir().unwrap();
        let copy = again_dir.path().join("草稿.wemd");
        std::fs::copy(root.path().join("资料").join("草稿.wemd"), &copy).unwrap();
        let repeat = collect(
            &json!({ "workspace": fixture.workspace, "folder": "资料2", "path": copy }),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(
            matches!(repeat, AppError::BadRequest(ref message)
                if message.contains("已经在知识库") && message.contains("d8")),
            "{repeat}"
        );
        assert!(copy.is_file(), "被拒的重复收录不动源文件");
        assert!(!root.path().join("资料2").exists(), "目标文件夹都没建");
    }
}
