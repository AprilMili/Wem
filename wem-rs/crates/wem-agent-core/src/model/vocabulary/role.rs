//! 角色：发给模型时这条内容算谁的（内部这一份）。
//!
//! 出线那条消息（wem-protocol 的 AgentMessage）没有角色：它记的是「谁说的」的来源
//! 标识，角色由模型接口那一侧按消息种类投影出来。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::System => "system",
            Self::User => "user",
            Self::Assistant => "assistant",
        })
    }
}
