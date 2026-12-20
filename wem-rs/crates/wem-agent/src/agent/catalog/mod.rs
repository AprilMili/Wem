//! catalog — 模型目录与路由：端点声明、路由表、发现、从模型设置构建目录、
//! 整份替换的目录快照。只许依赖 core 与 agent::config（解析要读 agent 的模型名）。
//!
//! 判据：改窗口预算只动这里；加一个厂商只动声明的数据（declaration）。
//! 与内核的分工：本目录回答「用哪个端点、这一轮用哪个模型」，core 的 model
//! 回答「协议怎么说话」——依赖方向 本目录 → core::model。

pub mod build;
mod by_name;
pub mod catalog;
pub mod declaration;
pub mod discovery;
pub mod model_settings;
pub mod route;
mod selection;
pub mod snapshot;

pub use build::build_catalog;
pub use by_name::ByNameSelector;
pub use catalog::{Catalog, ModelEntry};
pub use declaration::{EndpointInfo, ModelInfo};
pub use model_settings::{CompactionConfig, ModelSettings, RouteConfig};
pub use route::{Credential, Endpoint, RoutePolicy};
pub use selection::{ModelSelection, ModelSelectionPath, parse_model_selection};
pub use snapshot::{CatalogHandle, CatalogSnapshot};
