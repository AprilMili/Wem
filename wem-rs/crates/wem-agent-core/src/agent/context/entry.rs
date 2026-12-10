//! ModelContext 中的有序条目：环境项与对话消息共用一份列表，由 ContextType 区分。
//!
//! system 与工具声明是 ModelContext 的字段（恒在、结构上必然唯一），不在条目里：
//! 它们的位置不是这一列顺序的事。

use crate::agent::ledger::LedgerMessage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ContextType {
    Environment,
    Message,
}

#[derive(Clone, Debug)]
pub enum ContextEntry {
    Runtime { initial: bool, content: String },
    Hook(LedgerMessage),
    Message(LedgerMessage),
}

impl ContextEntry {
    pub fn context_type(&self) -> ContextType {
        match self {
            Self::Message(_) => ContextType::Message,
            Self::Runtime { .. } | Self::Hook(_) => ContextType::Environment,
        }
    }
}
