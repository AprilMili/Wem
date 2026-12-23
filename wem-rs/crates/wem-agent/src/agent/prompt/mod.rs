//! prompt — 文案组件：产品默认措辞 DefaultPrompt（内核 PromptText 的每一个变体各一句），
//! 以及模型写错工具名时的纠错建议（它只是回给模型的那句话）。
//! 只许依赖 wem_agent_core；不认识会话、上下文、工具。

mod default;
mod suggestion;

pub use default::DefaultPrompt;
