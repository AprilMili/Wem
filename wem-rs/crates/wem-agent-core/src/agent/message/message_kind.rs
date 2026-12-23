//! 消息记录里一条消息在上下文里的语义类别（内部这一份）。
//!
//! 出线的另一份同名（wem-protocol 的 message），由 daemon 投影过去：那边
//! 是字符串标签，这里是封闭枚举。
//!
//! 内核只留它机制上要辨的那几档：对话形状（压缩边界、历史可见性）、压缩替身、
//! 内核自己塞给模型的机器提示。业务自己的种类走 Custom 开放档——标签由业务给，
//! 内核只当「一条进对话流、用户侧的文本消息」，不对标签做判断。

use std::sync::Arc;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MessageKind {
    Conversation,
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
            Self::Conversation => "conversation",
            Self::Compact => "compact",
            Self::Notice => "notice",
            Self::Custom(label) => label,
        }
    }

    /// 串 → 种类。不认识的串整个落 Custom：业务标签原样读回来
    pub fn from_label(label: &str) -> Self {
        match label {
            "conversation" => Self::Conversation,
            "compact" => Self::Compact,
            "notice" => Self::Notice,
            other => Self::Custom(Arc::from(other)),
        }
    }

    /// 是否属于用户可见的对话历史；压缩摘要是折叠历史的替身，不算
    pub fn is_history_visible(&self) -> bool {
        !matches!(self, Self::Compact)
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

    /// 业务种类只带一个标签：认识的串落已知档，不认识的整串落 Custom 并原样写回
    #[test]
    fn a_business_label_roundtrips_through_the_persisted_string() {
        let kind = MessageKind::from_label("business_label");
        assert_eq!(kind, MessageKind::Custom(Arc::from("business_label")));
        assert_eq!(kind.label(), "business_label");
        assert!(
            kind.is_history_visible(),
            "业务种类照常进对话历史（不进的只有压缩摘要）"
        );
        assert_eq!(MessageKind::from_label("notice"), MessageKind::Notice);
        assert_eq!(
            MessageKind::from_label("conversation"),
            MessageKind::Conversation
        );
    }
}
