//! 一条消息里装的东西（内部这一份）。
//!
//! 这是内核记历史、模型接口投影给各家模型用的形状；出线的那一份在
//! wem-protocol，由 daemon 逐块翻过去（两份定义各自独立，加一种块两边都会
//! 编译不过）。
//!
//! ## 工具配对铁律
//!
//! AI 与工具的配合在数据上是一问一答，靠 id 配对：
//!
//! ```text
//! Assistant 消息: [ToolUse(id="abc", name="read_file", 参数)]
//! User      消息: [ToolResult(tool_use_id="abc", content=[Text("文件内容...")])]
//! ```
//!
//! - ToolUse.id 与 ToolResult.tool_use_id 必须一一对应，不可拆散——改写历史的路径（如压缩）删旧消息时必须整对保留或整对删除，
//!   孤儿 tool_result 会导致 Anthropic/DeepSeek 端点 400
//! - 同一轮的多个 tool_result 必须合并在一条 User 消息里，且与 tool_use 同序（Anthropic 协议严格要求，乱序也是 400）
//! - ToolResult 挂在 User 角色上：工具结果以「用户」身份喂回模型，
//!   这是 Anthropic Messages 接口的规矩
//!
//! ## 思考链回传
//!
//! 思考落在 ContentBlock::Thinking，随 assistant 消息进历史；三家各自怎么回传
//! 在 api/ 的实现里投影。两条约束：带工具调用的 Chat 轮次必须把思考回传，否则
//! 400；Anthropic 的 thinking 块必须带原签名，没有签名的默认转成普通文本块
//! （端点标了 allow_empty_signature 的按空签名形态保留）。
//!
//! ## 多模态规矩
//!
//! 图片输入是 ContentBlock::Image，只存路径不存数据（DB/事件流轻、资产文件化、
//! 可追溯）。路径指向会话数据目录里的内容寻址快照；width/height 是读图时按
//! EXIF 摆正后的显示尺寸，给 token 估算与摘要用，老记录没有这两项照读。
//! 媒体类型从扩展名推断（image_media_type），读取和 base64 编码延迟到投影时
//! （api/ 三个实现里）才做。三家报文的投影：
//!
//! - Chat：content 数组加 image_url 块（data: URL 内嵌 base64）
//! - Responses：input_image 块；工具结果里的图片走不通（function_call_output
//!   的 output 是纯字符串），投影时拆成相邻的 user 消息发
//! - Anthropic：image 块（base64 source）；工具结果图片直接放 tool_result 的
//!   content 数组（报文直通，本模型的形状即 Anthropic 的形状）
//!
//! ToolResult.content 是块数组（与 Anthropic 一致），合法子块只有 Text 和 Image
//! ——压缩路径丢弃图片时只删 Image 子块，铁律照守。
//!
//! ## 序列化
//!
//! 消息记录里消息按 serde 标签式（tag = "type"，snake_case）落盘，如
//! {"type":"tool_use","id":"...","name":"...","input":{...}}。写着这一段的
//! 字段与老消息记录行逐字一致，换形状会让历史读不回来。

use serde::{Deserialize, Serialize};

use crate::model::tool_def::ToolDef;
use crate::model::vocabulary::Role;
use crate::model::vocabulary::tag::Tag;

/// Thinking 只出现在 Assistant 消息里，回传规矩见文件头「思考链回传规矩」；
/// Image 的投影见「多模态规矩」。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Thinking {
        text: String,
        /// Anthropic 系端点的思考签名：收到时随流捕获、原样落盘，回传时随块
        /// 带回（见文件头「思考链回传规矩」）；其他协议恒 None
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
    ToolResult {
        tool_use_id: String,
        /// 合法子块：Text / Image
        content: Vec<ContentBlock>,
        #[serde(default)]
        is_error: bool,
        /// 完整结果已落盘时的结构化引用；投影时转成模型可读文本。
        #[serde(default, skip_serializing_if = "Option::is_none")]
        artifact: Option<ToolArtifactRef>,
        /// 这次调用转成后台任务时任务的 id（其余 None）。客户端凭它把任务卡挂到
        /// 发起它的那条消息后面，不再去正文里搜 id
        #[serde(default, skip_serializing_if = "Option::is_none")]
        task_id: Option<String>,
        /// 这次结果交回的机器可读事实（见 tag）。事实挂在结果块上：摘要顶替了
        /// 那条消息，事实就跟着消失，不另成一份真相
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        tags: Vec<Tag>,
    },
    /// 图片输入（只存快照路径；投影时读文件转 base64，媒体类型按扩展名推断）。
    /// width/height 是摆正后的显示尺寸；老记录没有（None）时 token 估算退回常量
    Image {
        path: String,
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
    },
    /// 工具表变化。两侧都是完整定义：同名改定义记为 removed 旧 + added 新
    ToolChange {
        #[serde(default)]
        added: Vec<ToolDef>,
        #[serde(default)]
        removed: Vec<ToolDef>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolArtifactRef {
    pub path: String,
    pub original_bytes: u64,
}

impl ToolArtifactRef {
    pub fn model_reference(&self) -> String {
        format!(
            "[full output saved to: {} ({} bytes)]",
            self.path, self.original_bytes
        )
    }
}

impl ContentBlock {
    /// 内容块与角色的搭配规律，只此一条（来自模型协议）：思考与工具调用只能在
    /// 助手侧，工具结果只能在用户侧，正文与图片两侧都行。AgentMessage::build
    /// 与 wem-protocol 的 MessageView::build 各自照同一份语义核
    pub fn fits_role(&self, role: Role) -> bool {
        match self {
            ContentBlock::Thinking { .. } | ContentBlock::ToolUse { .. } => role == Role::Assistant,
            ContentBlock::ToolResult { .. } | ContentBlock::ToolChange { .. } => role == Role::User,
            ContentBlock::Text { .. } | ContentBlock::Image { .. } => true,
        }
    }

    /// 图片扩展名 → MIME 类型；非图片扩展名返回 None。
    /// 判断「文件是不是图片」（read_file 等）与投影时取 MIME 共用这一处。
    /// 只列三家协议通吃的格式（Anthropic 仅 png/jpeg/gif/webp，bmp 会被 400）。
    pub fn image_media_type(path: &str) -> Option<&'static str> {
        let ext = path.rsplit('.').next()?.to_ascii_lowercase();
        match ext.as_str() {
            "png" => Some("image/png"),
            "jpg" | "jpeg" => Some("image/jpeg"),
            "gif" => Some("image/gif"),
            "webp" => Some("image/webp"),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ContentBlock;
    use crate::model::vocabulary::Role;

    #[test]
    fn image_media_type_cases() {
        assert_eq!(
            ContentBlock::image_media_type("a/b/c.PNG"),
            Some("image/png")
        );
        assert_eq!(
            ContentBlock::image_media_type("photo.Jpg"),
            Some("image/jpeg")
        );
        assert_eq!(
            ContentBlock::image_media_type("anim.webp"),
            Some("image/webp")
        );
        assert_eq!(ContentBlock::image_media_type("doc.pdf"), None);
        assert_eq!(ContentBlock::image_media_type("noext"), None);
        // bmp 不在协议通吃清单（Anthropic 400），明确不识别
        assert_eq!(ContentBlock::image_media_type("old.bmp"), None);
    }

    /// 老消息记录里的 Image 只有 path：两个尺寸字段缺省读成 None
    #[test]
    fn old_image_record_without_dimensions_still_decodes() {
        let block: ContentBlock =
            serde_json::from_value(serde_json::json!({ "type": "image", "path": "shot.png" }))
                .unwrap();
        assert_eq!(
            block,
            ContentBlock::Image {
                path: "shot.png".into(),
                width: None,
                height: None,
            }
        );
    }

    #[test]
    fn tool_change_is_user_side_only_and_roundtrips() {
        let block = ContentBlock::ToolChange {
            added: vec![crate::model::ToolDef {
                name: "grep".into(),
                description: "搜".into(),
                input_schema: serde_json::json!({ "type": "object" }),
            }],
            removed: Vec::new(),
        };
        assert!(block.fits_role(Role::User));
        assert!(!block.fits_role(Role::Assistant));
        let encoded = serde_json::to_value(&block).unwrap();
        assert_eq!(encoded["type"], "tool_change");
        assert_eq!(
            serde_json::from_value::<ContentBlock>(encoded).unwrap(),
            block
        );
    }
}
