//! 工具层的接口与登记，对外统一从 crate::agent::tools 取。
//!
//! 写工具的人只读这个目录。编辑守卫、读追踪的具体实现、编辑快照与工具产物
//! 的存储出口在 wem-agent；
//! 工具测试共用的夹具在 crate 根的 tests 子树（crate::tests）。

pub(crate) mod agent_tool_set;
pub(crate) mod artifact_store;
pub(crate) mod context_facts;
pub mod interface;
pub(crate) mod pairing;
pub mod result;
pub(crate) mod spec;
pub mod tool_args;
pub mod tool_context;
pub mod tool_registry;
