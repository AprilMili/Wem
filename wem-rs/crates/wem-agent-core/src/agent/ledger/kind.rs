//! 消息记录里一条消息在上下文里的语义类别（内部这一份）。
//!
//! 出线的另一份同名（wem-protocol 的 message），由 daemon 逐档投影过去：那边
//! 加一种种类，投影的 match 先编译不过。
//!
//! 内核只留它机制上要辨的那几档：对话形状（role 映射与工具配对）、压缩替身、
//! 环境层、内核自己塞给模型的机器提示。业务自己的种类走 Custom 开放档——标签
//! 由业务给，内核只当「一条进对话流、user 侧的文本消息」，不对标签做判断。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::model::vocabulary::ContentBlock;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MessageKind {
    User,
    Assistant,
    ToolResult,
    Environment,
    Compact,
    Notice,
    /// 业务自己的种类：标签就是落库与出线写的那个串，内核不解释它
    Custom(Arc<str>),
}

impl MessageKind {
    /// 落库与出线用的串：已知档是固定词，Custom 是业务给的标签。库里的 kind 列
    /// 与 payload 的 kind 字段写的就是它，改词等于把老行读丢
    pub fn label(&self) -> &str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::ToolResult => "tool_result",
            Self::Environment => "environment",
            Self::Compact => "compact",
            Self::Notice => "notice",
            Self::Custom(label) => label,
        }
    }

    /// 串 → 种类。不认识的串整个落 Custom：老行里的业务标签因此原样读回来，
    /// 不用迁数据
    pub fn from_label(label: &str) -> Self {
        match label {
            "user" => Self::User,
            "assistant" => Self::Assistant,
            "tool_result" => Self::ToolResult,
            "environment" => Self::Environment,
            "compact" => Self::Compact,
            "notice" => Self::Notice,
            other => Self::Custom(Arc::from(other)),
        }
    }

    /// 是否属于用户可见的对话历史；控制记录与现场注入不算
    pub fn is_history_visible(&self) -> bool {
        !matches!(self, Self::Environment | Self::Compact)
    }

    /// 该种类能不能装这个内容块。构造纪律只有这一份：AgentMessage::build 照它核；
    /// 文本类种类「至少有正文」由各自的构造入口保证。
    pub(crate) fn accepts(&self, block: &ContentBlock) -> bool {
        match self {
            Self::User => matches!(
                block,
                ContentBlock::Text { .. } | ContentBlock::Image { .. }
            ),
            Self::Assistant => matches!(
                block,
                ContentBlock::Text { .. }
                    | ContentBlock::Thinking { .. }
                    | ContentBlock::ToolUse { .. }
            ),
            Self::ToolResult => matches!(block, ContentBlock::ToolResult { .. }),
            // 注入类、系统提示与业务种类只有正文：模型区分「谁在说」靠 sender，
            // 不靠种类
            Self::Environment | Self::Compact | Self::Notice | Self::Custom(_) => {
                matches!(block, ContentBlock::Text { .. })
            }
        }
    }
}

impl std::fmt::Display for MessageKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

impl Serialize for MessageKind {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.label())
    }
}

impl<'de> Deserialize<'de> for MessageKind {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let label = String::deserialize(deserializer)?;
        Ok(Self::from_label(&label))
    }
}

#[cfg(test)]
mod tests {
    use super::MessageKind;
    use std::sync::Arc;

    /// 业务种类只带一个标签：认识的串落已知档，不认识的整串落 Custom 并原样写回。
    /// 库里老行（kind 写的是业务那一串）因此读得回来，不用迁数据
    #[test]
    fn a_business_label_roundtrips_through_the_persisted_string() {
        let kind = MessageKind::from_label("business_label");
        assert_eq!(kind, MessageKind::Custom(Arc::from("business_label")));
        assert_eq!(kind.label(), "business_label");
        assert!(
            kind.is_history_visible(),
            "业务种类照常进对话历史（不进的只有环境注入与压缩摘要）"
        );
        assert_eq!(MessageKind::from_label("notice"), MessageKind::Notice);
    }
}
