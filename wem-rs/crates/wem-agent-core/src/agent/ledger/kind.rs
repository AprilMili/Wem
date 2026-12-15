//! 一条账本消息在上下文里的语义类别（内部这一份）。
//!
//! 出线的另一份同名（wem-protocol 的 message），由 daemon 逐档投影过去：那边
//! 加一种种类，投影的 match 先编译不过。

use serde::{Deserialize, Serialize};

use crate::vocabulary::ContentBlock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    User,
    Assistant,
    ToolResult,
    Environment,
    Hook,
    Compact,
    /// 另一个 agent 发来的消息：内核只认「这是条 agent 来的」，谁发的、什么角色是
    /// 业务的事。持久串仍是 sub_agent——库里老行写的就是它，换名只换枚举不换数据
    #[serde(rename = "sub_agent")]
    Agent,
    Notice,
}

impl MessageKind {
    /// 是否属于用户可见的对话历史；控制记录与现场注入不算。
    pub fn is_history_visible(self) -> bool {
        matches!(
            self,
            Self::User | Self::Assistant | Self::ToolResult | Self::Agent | Self::Notice
        )
    }

    /// 该种类能不能装这个内容块。构造纪律只有这一份：LedgerMessage::build 照它核；
    /// 文本类种类「至少有正文」由各自的构造入口保证。
    pub(crate) fn accepts(self, block: &ContentBlock) -> bool {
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
            // 注入类与系统提示只有正文：模型区分「谁在说」靠 sender，不靠种类
            Self::Environment | Self::Hook | Self::Compact | Self::Agent | Self::Notice => {
                matches!(block, ContentBlock::Text { .. })
            }
        }
    }
}

impl std::fmt::Display for MessageKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::ToolResult => "tool_result",
            Self::Environment => "environment",
            Self::Hook => "hook",
            Self::Compact => "compact",
            // 库里的 kind 列：老行写的就是这个串，中性的枚举名不改数据
            Self::Agent => "sub_agent",
            Self::Notice => "notice",
        })
    }
}
