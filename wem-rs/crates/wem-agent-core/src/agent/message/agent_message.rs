//! 消息记录里的一条消息。
//!
//! 内核自己用的那一份。出线的另一份在 wem-protocol（MessageView，多一个时间戳），
//! 由 daemon 在出线处逐块、逐档投影。时刻不在这里：它属于持久层
//! （agent_messages 的 created_at_ms 列），同一条消息在内存里没有「什么时候
//! 写的」这个问题。
//!
//! ## 构造纪律
//!
//! 角色与内容块的搭配只有一条规律（ContentBlock::fits_role）：思考与工具调用
//! 只能在助手侧，工具结果只能在用户侧。它由唯一构造入口（下面 impl 的各构造
//! 函数）守着，字段不开放；改写历史（截断正文、丢过程块、修工具配对）走
//! content_mut，它不改角色与种类。

use crate::model::ToolDef;
use crate::model::vocabulary::{ContentBlock, Role};
use serde::{Deserialize, Serialize};

use super::MessageKind;

// 字段私有：角色与内容块能不能搭配，由构造函数说了算；反序列化不设防——
// 历史数据按当时写下的样子还原
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentMessage {
    /// 这条消息在模型那一侧算谁的（用户 / 助手），模型协议的硬要求。
    role: Role,
    /// 消息在上下文中的语义类别。该字段封闭，驱动历史重放与出线投影。
    kind: MessageKind,
    content: Vec<ContentBlock>,
}

impl AgentMessage {
    // ─── 构造 ─────────────────────────────────────────────
    //
    // 每个种类一个入口，角色、种类与内容形状在入口处配好。角色只有用户与
    // 助手两种：注入类（提示、业务标签、压缩摘要）都在用户侧。

    pub fn user(text: impl Into<String>) -> Self {
        Self::user_blocks(vec![ContentBlock::Text { text: text.into() }])
    }

    /// 用户消息的块式形态（正文 + 附件图片）
    pub fn user_blocks(blocks: Vec<ContentBlock>) -> Self {
        Self::build(Role::User, MessageKind::Conversation, blocks)
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self::assistant_blocks(vec![ContentBlock::Text { text: text.into() }])
    }

    /// 助手消息的块式形态（思考 + 正文 + 工具调用）
    pub fn assistant_blocks(blocks: Vec<ContentBlock>) -> Self {
        Self::build(Role::Assistant, MessageKind::Conversation, blocks)
    }

    pub fn tool_result(
        tool_use_id: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self::tool_results(vec![ContentBlock::ToolResult {
            tool_use_id: tool_use_id.into(),
            content: vec![ContentBlock::Text {
                text: content.into(),
            }],
            is_error,
            artifact: None,
            task_id: None,
            tags: Vec::new(),
        }])
    }

    /// 一条工具结果消息装多个结果块：一步的全部结果合并在一条里（并行批次
    /// 必须同序）、带图片、带 artifact 的都走这里，块由调用方拼
    pub fn tool_results(blocks: Vec<ContentBlock>) -> Self {
        Self::build(Role::User, MessageKind::Conversation, blocks)
    }

    /// 压缩摘要（折叠历史的替身）
    pub fn compact(text: impl Into<String>) -> Self {
        Self::build(
            Role::User,
            MessageKind::Compact,
            vec![ContentBlock::Text { text: text.into() }],
        )
    }

    /// 业务自己的种类：标签由业务给（落库与出线都写它），内核只当一条文本消息
    pub fn custom(label: impl Into<std::sync::Arc<str>>, text: impl Into<String>) -> Self {
        Self::build(
            Role::User,
            MessageKind::Custom(label.into()),
            vec![ContentBlock::Text { text: text.into() }],
        )
    }

    /// 系统提示、任务通知、机器催促
    pub fn notice(text: impl Into<String>) -> Self {
        Self::build(
            Role::User,
            MessageKind::Notice,
            vec![ContentBlock::Text { text: text.into() }],
        )
    }

    /// 工具表变化通知：正文供模型看到增减/定义更新的文字说明，块供 provider
    /// 投影 additional_tools 与历史反推基线
    pub fn tool_change(
        added: Vec<ToolDef>,
        removed: Vec<ToolDef>,
        text: impl Into<String>,
    ) -> Self {
        Self::build(
            Role::User,
            MessageKind::Notice,
            vec![
                ContentBlock::Text { text: text.into() },
                ContentBlock::ToolChange { added, removed },
            ],
        )
    }

    /// 唯一内核：三个字段在这里凑齐，顺手核对角色与内容块的搭配。
    /// 不合法是调用方的 bug，debug 构建（含全部测试）当场停下，线上不为它
    /// 付运行期分支
    fn build(role: Role, kind: MessageKind, content: Vec<ContentBlock>) -> Self {
        debug_assert!(
            content.iter().all(|block| block.fits_role(role)),
            "{role:?} 不接受这些内容块: {content:?}"
        );
        Self {
            role,
            kind,
            content,
        }
    }

    // ─── 读 ───────────────────────────────────────────────

    pub fn role(&self) -> Role {
        self.role
    }

    pub fn kind(&self) -> &MessageKind {
        &self.kind
    }

    pub fn content(&self) -> &[ContentBlock] {
        &self.content
    }

    /// 改写块内容：丢弃过程块、截断正文、修工具调用与结果的配对都在这上面
    /// 做（历史重写不改种类，也不该把块换成另一侧才有的类型）
    pub fn content_mut(&mut self) -> &mut Vec<ContentBlock> {
        &mut self.content
    }

    /// 这条消息带着工具结果块：一步的全部结果合成一条用户侧消息，一条里可以
    /// 有好几个块
    pub fn has_tool_result(&self) -> bool {
        self.content
            .iter()
            .any(|block| matches!(block, ContentBlock::ToolResult { .. }))
    }

    pub fn text_content(&self) -> Option<&str> {
        self.content.iter().find_map(|b| match b {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::AgentMessage;
    use crate::agent::message::MessageKind;
    use crate::model::vocabulary::{ContentBlock, Role};

    /// 序列化形状是消息记录里那一列的约定：三个字段平铺。没有时间戳——时刻在
    /// agent_messages 的列上，不在消息自己身上
    #[test]
    fn ledger_message_serializes_as_three_fields() {
        let encoded = serde_json::to_value(AgentMessage::user("hi")).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "role": "user",
                "kind": "conversation",
                "content": [{ "type": "text", "text": "hi" }],
            })
        );
    }

    /// 工具结果块是用户侧的：助手消息装它当场停下（模型协议不接受）
    #[test]
    #[should_panic(expected = "不接受这些内容块")]
    fn assistant_rejects_a_tool_result_block() {
        let _ = AgentMessage::assistant_blocks(vec![ContentBlock::ToolResult {
            tool_use_id: "t1".into(),
            content: vec![ContentBlock::Text { text: "x".into() }],
            is_error: false,
            artifact: None,
            task_id: None,
            tags: Vec::new(),
        }]);
    }

    /// 老消息记录行带着 created_at_ms 字段（接口形状直接落过盘）：反序列化忽略
    /// 不认识的键，历史读得回来
    #[test]
    fn old_payload_with_a_timestamp_still_decodes() {
        let payload = serde_json::json!({
            "role": "user",
            "kind": "conversation",
            "content": [{ "type": "text", "text": "old row" }],
            "created_at_ms": 42,
        });
        let message: AgentMessage = serde_json::from_value(payload).unwrap();
        assert_eq!(message.role(), Role::User);
        assert_eq!(message.kind(), &MessageKind::Conversation);
        assert_eq!(message.text_content(), Some("old row"));
    }

    #[test]
    fn tool_change_notice_serializes_text_then_change_block() {
        let def = crate::model::ToolDef {
            name: "read_file".into(),
            description: "读文件".into(),
            input_schema: serde_json::json!({ "type": "object" }),
        };
        let encoded = serde_json::to_value(AgentMessage::tool_change(
            vec![def.clone()],
            Vec::new(),
            "工具已变化",
        ))
        .unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "role": "user",
                "kind": "notice",
                "content": [
                    { "type": "text", "text": "工具已变化" },
                    { "type": "tool_change", "added": [def], "removed": [] },
                ],
            })
        );
    }
}
