//! catalog 各文件单元测试共用的夹具：端点声明、报错提取、路由表与假 provider。
//!
//! 只在测试里编译（模块声明上标了 cfg(test)）。

use std::collections::BTreeMap;
use std::sync::Arc;

use wem_agent_core::model::GenerationEvent;
use wem_agent_core::model::ModelApi;
use wem_provider::{EndpointConfig, ModelApiFactory, ModelApiKind};

use super::declaration::{EndpointInfo, ModelInfo, test_model};
use super::model_catalog::{Catalog, ModelEntry};
use super::model_settings::RouteConfig;

pub(super) fn config() -> EndpointConfig {
    EndpointConfig::default()
}

pub(super) fn info(id: &str, models: Vec<ModelInfo>) -> EndpointInfo {
    let mut info = EndpointInfo::blank(id);
    info.models = models;
    info
}

pub(super) fn registry_error(result: Result<Catalog, String>) -> String {
    match result {
        Ok(_) => panic!("expected registry error"),
        Err(error) => error,
    }
}

/// 目录解析失败的报错（Ok/Err 都只取错误文本）
pub(super) fn resolve_error(result: Result<&ModelEntry, String>) -> String {
    match result {
        Ok(_) => panic!("expected resolve error"),
        Err(error) => error,
    }
}

/// 只有一条路由 auto，名单按传入顺序
pub(super) fn routes_auto(endpoints: &[&str]) -> BTreeMap<String, RouteConfig> {
    BTreeMap::from([(
        "auto".to_string(),
        RouteConfig {
            endpoints: endpoints.iter().map(|id| (*id).to_string()).collect(),
        },
    )])
}

/// 一个带 base_url 的端点声明（配置模板与声明里的地址一致，替身按它分派）
pub(super) fn routed_endpoint(
    id: &str,
    base_url: &str,
    models: &[&str],
) -> (EndpointConfig, EndpointInfo) {
    let mut info = info(
        id,
        models
            .iter()
            .map(|model| test_model(model, None))
            .collect::<Vec<_>>(),
    );
    info.base_url = base_url.to_string();
    (
        EndpointConfig {
            base_url: base_url.to_string(),
            ..config()
        },
        info,
    )
}

/// 按端点配置的 base_url 分派的造法：坏的那家直接失败，好的那家回一句话
pub(super) struct ByEndpoint;

impl ModelApiFactory for ByEndpoint {
    fn build(&self, _kind: ModelApiKind, config: &EndpointConfig) -> Arc<dyn ModelApi> {
        Arc::new(if config.base_url.contains("broken") {
            Stub(Err("broken endpoint"))
        } else {
            Stub(Ok("hello"))
        })
    }
}

/// 固定回报一句话或失败的假 provider
pub(super) struct Stub(pub(super) Result<&'static str, &'static str>);

#[async_trait::async_trait]
impl ModelApi for Stub {
    async fn stream_generation(
        &self,
        _system: &str,
        _messages: &[wem_agent_core::model::vocabulary::ModelMessage],
        _tools: &[wem_agent_core::model::ToolDef],
    ) -> Result<wem_agent_core::model::GenerationStream, wem_agent_core::model::ModelApiError> {
        // 与 complete_generation 同一口径：坏的那家失败、好的那家回一句话——
        // auto 的「谁服务的」要建流才知道，替身得能建流
        let text = self
            .0
            .map(str::to_string)
            .map_err(|reason| wem_agent_core::model::ModelApiError::Network(reason.to_string()))?;
        Ok(wem_agent_core::model::GenerationStream::new(Box::pin(
            futures::stream::once(async { Ok(GenerationEvent::TextDelta { text }) }),
        )))
    }

    async fn complete_generation(
        &self,
        _system: &str,
        _messages: &[wem_agent_core::model::vocabulary::ModelMessage],
        _tools: &[wem_agent_core::model::ToolDef],
    ) -> Result<String, wem_agent_core::model::ModelApiError> {
        self.0
            .map(str::to_string)
            .map_err(|reason| wem_agent_core::model::ModelApiError::Network(reason.to_string()))
    }
}
