//! assets.put 的形状：放进资源的结果。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::documents::DocumentSnapshot;

/// assets.put 的参数。data 是资源的字节写成 base64；mime 可以不给，扩展名从内容的
/// 前几个字节认。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AssetsPutParams {
    pub workspace: String,
    pub doc_id: String,
    #[serde(default)]
    #[ts(optional)]
    pub version: Option<String>,
    #[serde(default)]
    #[ts(optional)]
    pub mime: Option<String>,
    pub data: String,
}

/// assets.put 的返回。资源不进正文，所以快照的版本号和放进之前一样。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
pub struct AssetsPutResult {
    pub snapshot: DocumentSnapshot,
    /// 资源的 ID，32 个小写十六进制字符，图片块的 ref 填它。
    pub asset_id: String,
}
