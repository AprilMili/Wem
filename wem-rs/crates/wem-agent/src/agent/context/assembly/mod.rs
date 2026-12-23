//! 装配：决定这一步发给模型什么。
//!
//! pipeline 是有状态的那半（应用就绪压缩、采环境、装 system、触线压缩）；
//! 纯的那半（出口折叠与验证、冻结成 ModelContext）在内核的
//! wem_agent_core::agent::context::request_composer，整份 ModelContext →
//! ProviderInput 的投影在内核 runtime 的 provider_input，循环只经它拿 system 与
//! messages。system 是文案的编排：身份、规则、安全段、工具段怎么排，措辞来自
//! 内核的文案出口 Prompt。
//! 逐条消息 → Provider 的投影在顶层 projection（压缩阶段也用它拼摘要前缀）。

pub(super) mod environment;
pub(super) mod folder_doc;
pub(super) mod pipeline;

mod system;
