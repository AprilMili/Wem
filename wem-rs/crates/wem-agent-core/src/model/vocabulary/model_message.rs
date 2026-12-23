//! 发给模型的一条消息：来源已剥，只剩角色与内容块。
//!
//! 它是 AgentMessage 投影出来的形状（见 agent 的 context/projection）。
//! 它不上任何 RPC：只进模型请求。

use crate::model::vocabulary::content::ContentBlock;
use crate::model::vocabulary::role::Role;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ModelMessage {
    pub role: Role,
    pub content: Vec<ContentBlock>,
}

impl ModelMessage {
    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: vec![ContentBlock::Text { text: text.into() }],
        }
    }

    /// 纯文字工具结果（测试与手工构造用；生产路径的这条由投影产生）
    pub fn tool_result(
        tool_use_id: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self::tool_result_blocks(
            tool_use_id.into(),
            vec![ContentBlock::Text {
                text: content.into(),
            }],
            is_error,
        )
    }

    /// 含图片时用；合法子块 Text / Image
    pub fn tool_result_blocks(
        tool_use_id: impl Into<String>,
        content: Vec<ContentBlock>,
        is_error: bool,
    ) -> Self {
        let tool_use_id = tool_use_id.into();
        Self {
            role: Role::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
                artifact: None,
                task_id: None,
                tags: Vec::new(),
            }],
        }
    }

    pub fn text_content(&self) -> Option<&str> {
        self.content.iter().find_map(|b| match b {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
    }
}
