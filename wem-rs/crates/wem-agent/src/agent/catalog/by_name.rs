//! ByNameSelector — 独立使用的模型路由：按会话级设置里的模型名在目录里解析，
//! 不查会话配置表（没有会话可查）。每轮重新解析：目录换了，下一轮就是新路由

use wem_agent_core::agent::runtime::{ModelSelector, ResolveFailure};
use wem_agent_core::model::Model;

use crate::agent::catalog::build::resolve_configured;
use crate::agent::catalog::snapshot::{CatalogHandle, load};
use crate::agent::config::SessionAgentSettings;

pub struct ByNameSelector {
    settings: SessionAgentSettings,
    catalog: CatalogHandle,
}

impl ByNameSelector {
    pub fn new(settings: SessionAgentSettings, catalog: CatalogHandle) -> Self {
        Self { settings, catalog }
    }
}

impl ModelSelector for ByNameSelector {
    fn resolve(&self, _agent_id: &str) -> Result<Model, ResolveFailure> {
        resolve_configured(&self.settings, &load(&self.catalog).catalog, "")
    }
}
