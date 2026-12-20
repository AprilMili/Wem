//! 独立使用的默认实现：没有会话、没有产品的调用方靠这里配齐装配环境。

use std::path::Path;
use std::sync::{Arc, RwLock};

use tokio::sync::Mutex as AsyncMutex;
use wem_agent_core::agent::events::event_stream::AgentEventStream;
use wem_agent_core::agent::hook::SharedHooks;
use wem_agent_core::agent::permission::{PermissionEngine, RuleSet};
use wem_agent_core::agent::runtime::resources::ExecutionResources;
use wem_agent_core::agent::runtime::{InMemoryRecorder, ModelSelector, ResolveFailure};
use wem_agent_core::agent::tools::ToolRegistry;
use wem_agent_core::model::Model;

use crate::agent::config::AgentConfig;
use crate::agent::endpoints::selector::resolve_configured;
use crate::agent::folder::GitProbe;
use crate::agent::sessions::prompt_text::DefaultPrompt;
use crate::agent::sessions::runtime_config::{self, RuntimeConfig};
use crate::agent::stats::AgentStats;

use super::env::AssemblyEnv;

impl AssemblyEnv {
    /// 没有产品的调用方：一份全局配置加一个工具箱，其余按默认配齐。
    /// 内置工具注册进这个工具箱（依赖产品能力包的工具执行时会报错，只读类照常）；
    /// 没有后台作业；权限引擎是空规则集；内存记录器；事件流以 standalone / main
    /// 为身份；产物落在数据根的 sessions/standalone/tools 下；模型按配置里的名字解析。
    /// 想换哪一项，构造后直接改字段
    pub fn standalone(settings: RuntimeConfig, tools: Arc<ToolRegistry>) -> Self {
        crate::agent::tools::register_builtin_tools(&tools);
        let global_policy = settings.global_policy.clone();
        let hooks = SharedHooks::new(Arc::new(settings.hooks.clone()));
        Self {
            tools,
            execution: Arc::new(ExecutionResources::without_capabilities()),
            permission: Arc::new(AsyncMutex::new(PermissionEngine::from_parts(
                RuleSet::default(),
                Path::new("."),
                Vec::new(),
                false,
            ))),
            recorder: Arc::new(InMemoryRecorder::default()),
            sink: Arc::new(AgentEventStream::new("standalone", "main")),
            stats: Arc::new(AgentStats::new()),
            prompt: Arc::new(DefaultPrompt),
            probe: Arc::new(GitProbe),
            settings: runtime_config::snapshot(settings),
            hooks,
            artifacts: Arc::new(
                crate::agent::sessions::artifact_store::SessionArtifactStore::new("standalone"),
            ),
            selector: None,
            global_policy,
            enabled_sources: Arc::new(RwLock::new(Vec::new())),
        }
    }
}

/// 按配置里的模型名在目录里解析，不查会话配置表（没有会话可查）。
/// 每轮重新解析：目录换了，下一轮就是新路由
pub(crate) struct ByNameSelector {
    config: AgentConfig,
    settings: Arc<RuntimeConfig>,
}

impl ByNameSelector {
    pub(crate) fn new(config: AgentConfig, settings: Arc<RuntimeConfig>) -> Self {
        Self { config, settings }
    }
}

impl ModelSelector for ByNameSelector {
    fn resolve(&self, _agent_id: &str) -> Result<Model, ResolveFailure> {
        resolve_configured(&self.config, &self.settings.catalog, "")
    }
}
