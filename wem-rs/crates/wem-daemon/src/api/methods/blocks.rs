//! blocks.*：一篇文档的块树——插入、修改、移动、删除，以及搜索、取块。
//!
//! 搜正文、取块只读不占锁：一个正在改文档的人不该挡住别人预览。
//! 改的请求都可以带 version（调用方读到的版本），带了这个版本已经旧了就拒绝。

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;

use wem_protocol::wire::knowledge::{
    BlockChange, BlockNodeView, BlockSearchView, BlocksFromMarkdownParams,
    BlocksFromMarkdownResult, BlocksLookupParams, BlocksLookupResult, BlocksToMarkdownParams,
    BlocksToMarkdownResult, Position,
};

use crate::api::error::AppError;
use crate::api::wire::projection::{inbound, outbound};
use crate::api::wire::reply::{decode, to_value};
use crate::knowledge::Knowledge;

#[derive(Deserialize)]
struct InsertBlockParams {
    workspace: String,
    doc_id: String,
    #[serde(default)]
    version: Option<String>,
    block: BlockNodeView,
    /// 放到哪里。不给就是文档根的末尾。
    #[serde(default)]
    at: Position,
}

#[derive(Deserialize)]
struct UpdateBlockParams {
    workspace: String,
    doc_id: String,
    block_id: String,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    change: BlockChange,
}

#[derive(Deserialize)]
struct MoveBlockParams {
    workspace: String,
    doc_id: String,
    block_id: String,
    #[serde(default)]
    version: Option<String>,
    to: Position,
}

#[derive(Deserialize)]
struct DeleteBlockParams {
    workspace: String,
    doc_id: String,
    block_id: String,
    #[serde(default)]
    version: Option<String>,
}

#[derive(Deserialize)]
struct SearchParams {
    workspace: String,
    query: String,
    /// 只搜这一篇。不给就搜整个工作空间。
    doc_id: Option<String>,
    /// 最多回几条。不给用知识库那边的默认值。
    limit: Option<usize>,
}

/// blocks.insert：在文档里插一个块
pub(crate) async fn insert(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: InsertBlockParams = decode(params)?;
    let knowledge = knowledge.clone();
    let snapshot = crate::api::blocking(move || {
        knowledge
            .insert_block(
                &p.workspace,
                &p.doc_id,
                p.version.as_deref(),
                inbound::position(p.at),
                inbound::block_node(p.block),
            )
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::document_snapshot_view(snapshot))
}

/// blocks.update：改一个块的内容或属性
pub(crate) async fn update(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: UpdateBlockParams = decode(params)?;
    let knowledge = knowledge.clone();
    let snapshot = crate::api::blocking(move || {
        knowledge
            .update_block(
                &p.workspace,
                &p.doc_id,
                p.version.as_deref(),
                &p.block_id,
                inbound::block_change(p.change),
            )
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::document_snapshot_view(snapshot))
}

pub(crate) async fn r#move(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: MoveBlockParams = decode(params)?;
    let knowledge = knowledge.clone();
    let snapshot = crate::api::blocking(move || {
        knowledge
            .move_block(
                &p.workspace,
                &p.doc_id,
                p.version.as_deref(),
                &p.block_id,
                inbound::position(p.to),
            )
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::document_snapshot_view(snapshot))
}

/// blocks.delete：删掉一个块
pub(crate) async fn delete(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: DeleteBlockParams = decode(params)?;
    let knowledge = knowledge.clone();
    let snapshot = crate::api::blocking(move || {
        knowledge
            .delete_block(&p.workspace, &p.doc_id, p.version.as_deref(), &p.block_id)
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::document_snapshot_view(snapshot))
}

/// blocks.search：搜正文（只碰索引，不等改文档的锁）
pub(crate) async fn search(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: SearchParams = decode(params)?;
    let knowledge = knowledge.clone();
    let hits = crate::api::blocking(move || {
        knowledge
            .search_blocks(&p.workspace, &p.query, p.doc_id.as_deref(), p.limit)
            .map_err(AppError::from)
    })
    .await?;
    to_value(BlockSearchView {
        hits: hits.into_iter().map(outbound::search_hit_view).collect(),
    })
}

/// blocks.lookup：按块 ID 取块本身，连子块一起
pub(crate) async fn lookup(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: BlocksLookupParams = decode(params)?;
    let knowledge = knowledge.clone();
    let blocks = crate::api::blocking(move || {
        knowledge
            .lookup_blocks(&p.workspace, &p.block_ids)
            .map_err(AppError::from)
    })
    .await?;
    to_value(BlocksLookupResult {
        blocks: blocks
            .into_iter()
            .map(outbound::block_lookup_view)
            .collect(),
    })
}

/// blocks.to_markdown：几个块写成 Markdown。复制、导出走这里，换算只有内核这一份。
pub(crate) fn to_markdown(params: &Value) -> Result<Value, AppError> {
    let p: BlocksToMarkdownParams = decode(params)?;
    let blocks: Vec<_> = p.blocks.into_iter().map(inbound::block_node).collect();
    to_value(BlocksToMarkdownResult {
        markdown: wem_knowledge::transform::to_markdown(&blocks),
    })
}

/// blocks.from_markdown：一段 Markdown 写成块序列。粘贴、导入走这里；块的 ID 是新的。
pub(crate) fn from_markdown(params: &Value) -> Result<Value, AppError> {
    let p: BlocksFromMarkdownParams = decode(params)?;
    let blocks = wem_knowledge::transform::from_markdown(&p.markdown)
        .map_err(|error| AppError::BadRequest(error.to_string()))?;
    to_value(BlocksFromMarkdownResult {
        blocks: blocks.into_iter().map(outbound::block_node_view).collect(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::methods::documents;
    use crate::tests::{Fixture, insert_block, new_document, paragraph, top};

    #[tokio::test]
    async fn blocks_are_inserted_by_position_and_the_new_tree_comes_back() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "笔记").await;

        let one = insert_block(&fixture, &doc, paragraph("p1", "一"), json!({})).await;
        assert_eq!(top(&one), ["p1"]);
        let two = insert_block(
            &fixture,
            &doc,
            paragraph("p2", "二"),
            json!({ "after": "p1" }),
        )
        .await;
        assert_eq!(top(&two), ["p1", "p2"]);
        let with_list = insert_block(
            &fixture,
            &doc,
            json!({ "id": "l1", "type": "list" }),
            json!({}),
        )
        .await;
        assert_eq!(top(&with_list), ["p1", "p2", "l1"]);
        // 排进列表里，成为它的第一个孩子
        let nested = insert_block(
            &fixture,
            &doc,
            json!({ "id": "i1", "type": "list_item", "content": "项" }),
            json!({ "parent": "l1" }),
        )
        .await;
        assert_eq!(nested["document"]["children"][2]["children"][0]["id"], "i1");
        assert_ne!(nested["version"], with_list["version"], "每改一次版本都变");

        let doc_id = doc["document"]["id"].as_str().unwrap();
        assert_eq!(
            documents::get(
                &fixture.with_workspace(json!({ "doc_id": doc_id })),
                &fixture.knowledge
            )
            .await
            .unwrap(),
            nested,
            "再打开拿到的就是最后一次改动之后的树"
        );
    }

    #[tokio::test]
    async fn a_block_can_be_updated_moved_and_deleted() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "笔记").await;
        let doc_id = doc["document"]["id"].as_str().unwrap();
        insert_block(
            &fixture,
            &doc,
            json!({ "id": "h1", "type": "heading", "content": "标题", "props": { "level": 2 } }),
            json!({}),
        )
        .await;
        let with_p = insert_block(&fixture, &doc, paragraph("p1", "正文"), json!({})).await;

        // 改属性
        let level = update(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "block_id": "h1",
                "change": { "set_props": { "level": 3 } },
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(level["document"]["children"][0]["props"]["level"], 3);
        // 给 null 是清掉正文
        let cleared = update(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "block_id": "p1",
                "change": { "content": null },
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert!(cleared["document"]["children"][1].get("content").is_none());
        // 挪到标题前面
        let moved = r#move(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "block_id": "p1",
                "to": { "before": "h1" },
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(top(&moved), ["p1", "h1"]);
        // 删掉
        let deleted = delete(
            &fixture.with_workspace(json!({ "doc_id": doc_id, "block_id": "p1" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(top(&deleted), ["h1"]);
        assert_ne!(with_p["version"], deleted["version"]);
    }

    #[tokio::test]
    async fn search_returns_hits_with_their_text() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let one = new_document(&fixture, "甲").await;
        let two = new_document(&fixture, "乙").await;
        insert_block(&fixture, &one, paragraph("p1", "工具系统的笔记"), json!({})).await;
        insert_block(&fixture, &two, paragraph("p2", "别的内容"), json!({})).await;
        let one_id = one["document"]["id"].as_str().unwrap();

        let hits = search(
            &fixture.with_workspace(json!({ "query": "工具" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(
            hits["hits"],
            json!([{ "doc_id": one_id, "block_id": "p1", "body": "工具系统的笔记" }])
        );
        let none = search(
            &fixture.with_workspace(json!({
                "query": "工具",
                "doc_id": two["document"]["id"],
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(none["hits"], json!([]), "可以只搜一篇");
    }

    /// 协议文档写的上限是 200、缺省 50：要得再多也只回 200 条
    #[tokio::test]
    async fn search_stops_at_the_documented_limit() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "长文").await;
        for i in 0..205 {
            insert_block(
                &fixture,
                &doc,
                paragraph(&format!("p{i}"), &format!("关键词 {i}")),
                json!({}),
            )
            .await;
        }

        let unlimited = search(
            &fixture.with_workspace(json!({ "query": "关键词", "limit": 1000 })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(
            unlimited["hits"].as_array().unwrap().len(),
            200,
            "文档写的最多 200 条"
        );
        let default = search(
            &fixture.with_workspace(json!({ "query": "关键词" })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(
            default["hits"].as_array().unwrap().len(),
            50,
            "不传 limit 用缺省 50"
        );
    }

    #[tokio::test]
    async fn a_stale_version_is_refused_and_nothing_changes() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "笔记").await;
        let doc_id = doc["document"]["id"].as_str().unwrap();
        let first = doc["version"].as_str().unwrap();

        let second = insert_block(&fixture, &doc, paragraph("p1", "一"), json!({})).await;
        // 还拿着第一版的版本号来改：拒绝
        let error = insert(
            &fixture.with_workspace(json!({
                "doc_id": doc_id,
                "version": first,
                "block": paragraph("p2", "二"),
            })),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(error, AppError::VersionConflict(_)), "{error}");
        assert_eq!(
            documents::get(
                &fixture.with_workspace(json!({ "doc_id": doc_id })),
                &fixture.knowledge
            )
            .await
            .unwrap(),
            second,
            "被拒绝的改动没有落下"
        );
    }

    #[tokio::test]
    async fn lookup_returns_whole_blocks_and_nulls_for_the_missing() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let one = new_document(&fixture, "甲").await;
        let two = new_document(&fixture, "乙").await;
        insert_block(
            &fixture,
            &one,
            json!({ "id": "l1", "type": "list", "children": [
                { "id": "i1", "type": "list_item", "content": "项" }
            ] }),
            json!({}),
        )
        .await;
        insert_block(&fixture, &two, paragraph("p1", "正文"), json!({})).await;
        let one_id = one["document"]["id"].as_str().unwrap();
        let two_id = two["document"]["id"].as_str().unwrap();

        let looked = lookup(
            &fixture.with_workspace(json!({ "block_ids": ["l1", "p1", "nope"] })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(
            looked["blocks"],
            json!([
                {
                    "block_id": "l1", "doc_id": one_id, "doc_title": "甲",
                    "block": { "id": "l1", "type": "list", "props": {}, "children": [
                        { "id": "i1", "type": "list_item", "content": "项", "props": {}, "children": [] }
                    ] }
                },
                {
                    "block_id": "p1", "doc_id": two_id, "doc_title": "乙",
                    "block": { "id": "p1", "type": "paragraph", "content": "正文", "props": {}, "children": [] }
                },
                { "block_id": "nope", "doc_id": null, "doc_title": null, "block": null },
            ]),
            "块连子块一起交回，找不到的三样都是 null"
        );
    }

    /// 复制粘贴两头都走内核：Markdown 解析成块，块写回 Markdown，和原文一样。
    #[tokio::test]
    async fn markdown_goes_in_as_blocks_and_comes_back_out_as_the_same_text() {
        let parsed = from_markdown(
            &json!({ "markdown": "## 标题\n\n- 一\n  - 二\n\n```rust\nfn f() {}\n```\n" }),
        )
        .unwrap();
        assert_eq!(parsed["blocks"][0]["type"], "heading");
        assert_eq!(parsed["blocks"][0]["props"]["level"], 2);
        // 列表 → 第一项 → 项下的嵌套列表 → 嵌套列表的项
        assert_eq!(
            parsed["blocks"][1]["children"][0]["children"][0]["children"][0]["content"],
            "二"
        );
        assert_eq!(parsed["blocks"][2]["props"]["language"], "rust");

        let back = to_markdown(&json!({ "blocks": parsed["blocks"] })).unwrap();
        assert_eq!(
            back["markdown"],
            "## 标题\n\n- 一\n  - 二\n\n```rust\nfn f() {}\n```"
        );
    }
}
