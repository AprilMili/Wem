//! 独立使用的默认组件集：没有会话、没有产品的调用方靠这里一行配齐全部默认值。
//!
//! 模型按名字在目录里解析（端点由调用方给）；默认文案、默认上下文管理器、内存记录器、
//! 内置工具、空权限规则、没有后台作业；产物落在数据根的 sessions/standalone/tools 下。
//! 数据根由调用方传：这一层不认识机器布局。
//! 想换哪一项，拿到组件集后直接改字段，再 Agent::assemble。
//! 是自由函数而不是 ComponentSet 上的关联函数：ComponentSet 住在内核，inherent impl
//! 不能开在别的 crate。
//! 目录快照与组件集分两步给：要在装之前做出生检查的调用方（AgentBuilder）得同时拿到
//! 目录与工具箱；只要组件集的人用合在一起的 standalone

use std::path::Path;
use std::sync::Arc;

use wem_agent_core::agent::runtime::{
    ComponentSet, ContextManagerConfig, InMemoryRecorder, Prompt, PromptText, STANDALONE_SCOPE_ID,
};

use crate::agent::catalog::snapshot::handle as catalog_handle;
use crate::agent::catalog::{ByNameSelector, CatalogSnapshot, EndpointInfo, ModelSettings};
use crate::agent::config::SessionAgentSettings;
use crate::agent::context::{ContextManagerDeps, FixedProbe};
use crate::agent::prompt::DefaultPrompt;
use crate::agent::tools::ToolRegistry;

/// 独立使用的目录快照。模型名没写端点、又只给了一个端点时，用那个端点的 id 补前缀
pub fn standalone_catalog(
    model: &str,
    endpoints: Vec<EndpointInfo>,
) -> Result<CatalogSnapshot, String> {
    let selection = match (model.contains('/'), endpoints.first()) {
        (true, _) => model.to_string(),
        (false, Some(endpoint)) => format!("{}/{}", endpoint.id, model),
        (false, None) => {
            return Err("模型名没写端点时至少要给一个端点：.endpoint(…)".into());
        }
    };
    CatalogSnapshot::build(&ModelSettings {
        model: selection,
        endpoints,
        // 图片降级文案是模型可见的话：独立使用没有别的文案组件，取默认那套
        no_vision_text: Some(DefaultPrompt.text(PromptText::NoVisionSupport)),
        ..ModelSettings::default()
    })
}

/// 独立使用的默认组件集，按一份现成的目录快照与模型设置配齐
pub fn standalone_components(
    snapshot: CatalogSnapshot,
    settings: SessionAgentSettings,
    data_root: &Path,
) -> ComponentSet {
    let catalog = catalog_handle(snapshot);
    let prompt = Arc::new(DefaultPrompt);
    let tools = Arc::new(ToolRegistry::new());
    // 内置工具注册进这个工具箱（依赖产品能力包的工具执行时会报错，只读类照常）
    crate::agent::tools::register_builtin_tools(&tools, prompt.clone(), /* shell */ None);
    let recorder = Arc::new(InMemoryRecorder::default());
    // 文案只有一份：组件集与上下文管理器拿的是同一个 Prompt 的克隆
    let mut components = ComponentSet::new(
        Arc::new(ByNameSelector::new(settings, catalog.clone())),
        Arc::new(ContextManagerDeps {
            prompt: prompt.clone(),
            probe: Arc::new(FixedProbe::none()),
            catalog,
            config: ContextManagerConfig::default(),
        }),
        prompt,
    );
    components.tools = tools;
    // 与产品的会话目录同一布局（数据根下的 sessions/<作用域键>）：调用方给的根，这里只拼
    components.artifacts = Arc::new(crate::agent::storage::FileArtifactStore::new(
        &data_root.join("sessions"),
        STANDALONE_SCOPE_ID,
    ));
    // 记录器只放进组件集：上下文管理器出生时由内核从组件集里取（ContextShared），
    // 消息记录只有这一条写路径由结构保证
    components.recorder = recorder;
    components
}

/// 独立使用的默认组件集：目录快照 + 组件集一步配齐。模型设置只有模型名，其余跟缺省
pub fn standalone(
    model: &str,
    endpoints: Vec<EndpointInfo>,
    data_root: &Path,
) -> Result<ComponentSet, String> {
    let snapshot = standalone_catalog(model, endpoints)?;
    Ok(standalone_components(
        snapshot,
        SessionAgentSettings {
            model: model.to_string(),
            ..SessionAgentSettings::default()
        },
        data_root,
    ))
}
