//! 用哪个端点：声明的数据、路由表、发现与产品配置的合流。
//!
//! 判据：改窗口预算只动这里；加一个厂商只动声明的数据（declaration）。
//! 与内核的分工：本目录回答「用哪个端点、这一轮用哪个模型」，core 的 provider/
//! 回答「协议怎么说话」——依赖方向 本目录 → provider。

pub mod catalog;
pub mod declaration;
pub mod discovery;
pub mod route;
mod selection;
pub mod selector;

pub use catalog::{Catalog, ModelEntry};
pub use declaration::{EndpointInfo, ModelInfo};
pub use route::{Credential, Endpoint, RoutePolicy};
pub use selection::{ModelSelection, ModelSelectionPath, parse_model_selection};
pub use selector::{AgentConfigTable, ConfigSelector, build_catalog};
