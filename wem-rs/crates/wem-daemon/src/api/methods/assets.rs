//! assets.*：资源（图片等）进文档的包。

use std::sync::Arc;

use serde_json::Value;

use wem_protocol::wire::knowledge::AssetsPutParams;

use crate::api::error::AppError;
use crate::api::wire::projection::outbound;
use crate::api::wire::reply::{decode, decode_base64, to_value};
use crate::knowledge::Knowledge;

/// 进包要改文件，和改文档一样走工作空间的锁
pub(crate) async fn put(params: &Value, knowledge: &Arc<Knowledge>) -> Result<Value, AppError> {
    let p: AssetsPutParams = decode(params)?;
    let bytes = decode_base64(&p.data)
        .map_err(|error| AppError::BadRequest(format!("data 解不开 base64: {error}")))?;
    let knowledge = knowledge.clone();
    let put = crate::api::blocking(move || {
        knowledge
            .put_asset(
                &p.workspace,
                &p.doc_id,
                p.version.as_deref(),
                bytes,
                p.mime.as_deref(),
            )
            .map_err(AppError::from)
    })
    .await?;
    to_value(outbound::assets_put_result_view(put))
}

#[cfg(test)]
mod tests {
    use base64::Engine;
    use serde_json::json;

    use super::*;
    use crate::knowledge::KnowledgeEvent;
    use crate::tests::{Fixture, new_document};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";

    #[tokio::test]
    async fn an_asset_can_be_put_into_a_document_and_read_back() {
        let root = tempfile::tempdir().unwrap();
        let fixture = Fixture::new(root.path());
        let doc = new_document(&fixture, "笔记").await;
        let doc_id = doc["document"]["id"].as_str().unwrap();
        let mut events = fixture.knowledge.subscribe();

        let data = base64::engine::general_purpose::STANDARD.encode(PNG);
        let uploaded = put(
            &fixture.with_workspace(json!({ "doc_id": doc_id, "mime": "image/png", "data": data })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        let asset_id = uploaded["asset_id"].as_str().unwrap();
        assert_eq!(asset_id.len(), 32);
        assert!(
            asset_id
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
        );
        assert_eq!(uploaded["snapshot"], doc, "正文没动，交回的还是这一版");
        assert!(matches!(
            events.try_recv().unwrap(),
            KnowledgeEvent::Changed { workspace, doc_id: changed } if workspace == fixture.workspace && changed == doc_id
        ));

        let (mime, bytes) = fixture
            .knowledge
            .asset(&fixture.workspace, doc_id, asset_id)
            .unwrap();
        assert_eq!(bytes, PNG);
        assert_eq!(mime, "image/png");

        // 同一份内容再放一次，还是同一个 ID
        let again = put(
            &fixture.with_workspace(json!({ "doc_id": doc_id, "data": data })),
            &fixture.knowledge,
        )
        .await
        .unwrap();
        assert_eq!(again["asset_id"], uploaded["asset_id"]);

        let bad = put(
            &fixture.with_workspace(json!({ "doc_id": doc_id, "data": "***" })),
            &fixture.knowledge,
        )
        .await
        .unwrap_err();
        assert!(matches!(bad, AppError::BadRequest(_)), "{bad}");
    }
}
