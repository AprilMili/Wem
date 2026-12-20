//! 工具层的接口与登记，对外统一从 crate::agent::tools 取。
//!
//! 写工具的人只读这个目录。编辑守卫、读追踪的具体实现、编辑快照与工具产物
//! 的存储出口在 wem-agent；
//! 工具测试共用的夹具在 crate 根的 tests 子树（crate::tests）。

pub mod args;
pub(crate) mod artifact;
pub mod context;
pub mod interface;
pub(crate) mod pairing;
pub mod registry;
pub mod result;
pub(crate) mod spec;
pub(crate) mod tool_surface;
