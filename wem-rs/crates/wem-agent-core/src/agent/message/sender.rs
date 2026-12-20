//! 消息记录里的一条消息是谁发出的（内部这一份）。
//!
//! 出线的同名形状在 wem-protocol 的 sender，由 daemon 投影过来。两边必须一致：
//! 界面按它区分「谁在说」。

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MessageSender(String);

impl MessageSender {
    pub const USER: &'static str = "user";
    pub const ASSISTANT: &'static str = "assistant";
    pub const SYSTEM: &'static str = "system";
    pub const ENVIRONMENT: &'static str = "environment";
    pub const HOOK: &'static str = "hook";
    pub const TOOL: &'static str = "tool";

    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn source(id: impl AsRef<str>) -> Self {
        Self(format!("source:{}", id.as_ref()))
    }

    pub fn tool(id: impl AsRef<str>) -> Self {
        Self(format!("tool:{}", id.as_ref()))
    }

    pub fn agent(id: impl AsRef<str>) -> Self {
        Self(format!("agent:{}", id.as_ref()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for MessageSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for MessageSender {
    fn from(value: &str) -> Self {
        Self::new(value)
    }
}

impl From<String> for MessageSender {
    fn from(value: String) -> Self {
        Self::new(value)
    }
}
