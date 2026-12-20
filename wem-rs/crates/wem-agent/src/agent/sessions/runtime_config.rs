//! 全局生效配置：一份快照整体替换。
//!
//! 热重载 = 构建好新的 [`RuntimeConfig`] 再一次换掉；读的一方拿到的是同一个
//! `Arc`，所以「新模型 + 旧钩子」这种半新半旧的组合在结构上不存在。
//! 逐 agent 的活配置表不在这里（那是每个 agent 的 `AgentConfig`）。

use std::sync::{Arc, RwLock};

use wem_agent_core::agent::hook::HookEngine;
use wem_agent_core::agent::runtime::ContextPolicy;
use wem_agent_core::model::ModelApi;

use crate::agent::endpoints::{Catalog, ModelSelection};
use crate::agent::harness::HarnessConfigTable;
use crate::agent::settings::{AgentSettings, ContextLimits};

/// 一次替换的全部内容：改配置就是换这一整份
#[derive(Clone)]
pub struct RuntimeConfig {
    pub catalog: Catalog,
    pub hooks: HookEngine,
    pub max_sub_agents: usize,
    pub idle_timeout_secs: u64,
    pub context_limits: ContextLimits,
    /// 上下文策略的全局默认：AgentConfig.context_policy 为空的 agent 按它装配。
    /// 放在快照里而不放在 SessionDeps 里，热重载才换得掉它
    pub global_policy: ContextPolicy,
    /// harness 配置表：与其余事实同一批替换，读到的永远是同一版本
    pub harness: HarnessConfigTable,
    /// 压缩这一路的选择（`[agent].compaction.model` 解析出来的）；None = 沿用会话模型
    pub compaction_selection: Option<ModelSelection>,
    /// 压缩这一路的模型接口：选择解析出来后顺手造好（接口与模型成对，摘要要复用
    /// 前缀缓存）。每次触发时读，热重载即生效；None = 沿用会话模型
    pub compaction_api: Option<Arc<dyn ModelApi>>,
}

impl RuntimeConfig {
    /// 从 [agent] 段的内核设置造一版快照：目录、钩子、压缩选择一起解析，任一步
    /// 失败整份不成立。热重载与独立装配都从这里走，两边算出的快照才是同一个形状
    pub fn from_settings(
        settings: &AgentSettings,
        prompt: &dyn crate::agent::sessions::prompt_text::AssemblyPrompt,
    ) -> Result<Self, String> {
        let catalog = crate::agent::endpoints::build_catalog(settings, prompt)?;
        let hooks = HookEngine::new(settings.hooks.clone().into_iter().map(Into::into).collect());
        // 压缩这一路的选择：与 models 同一批解析（解析失败即整份不成立）
        let ids: Vec<String> = catalog.provider_ids();
        let compaction_selection = settings
            .compaction
            .model
            .as_deref()
            .map(|raw| {
                crate::agent::endpoints::parse_model_selection(&settings.routes, &ids, raw.trim())
            })
            .transpose()?;
        let compaction_api = compaction_api_for(&catalog, compaction_selection.as_ref());
        Ok(Self {
            catalog,
            hooks,
            max_sub_agents: settings.max_sub_agents,
            idle_timeout_secs: settings.idle_timeout_secs,
            context_limits: settings.context_limits,
            global_policy: settings.context_policy.clone(),
            harness: settings.harness.clone(),
            compaction_selection,
            compaction_api,
        })
    }

    /// 供应商目录建不出来时的启动兜底：未配置供应商不致命，内核照常服务，
    /// 配好供应商后热重载即生效。没有目录就解析不了压缩模型选择，配了也只能
    /// 先沿用会话模型，留一条 warn
    pub fn from_settings_with_empty_catalog(settings: &AgentSettings) -> Self {
        if settings.compaction.model.is_some() {
            tracing::warn!(
                "[agent].compaction.model 已配置，但供应商目录建不出来：压缩沿用会话模型，配置供应商后自动生效"
            );
        }
        Self {
            catalog: Catalog::empty(),
            hooks: HookEngine::new(settings.hooks.clone().into_iter().map(Into::into).collect()),
            max_sub_agents: settings.max_sub_agents,
            idle_timeout_secs: settings.idle_timeout_secs,
            context_limits: settings.context_limits,
            global_policy: settings.context_policy.clone(),
            harness: settings.harness.clone(),
            compaction_selection: None,
            compaction_api: None,
        }
    }
}

/// 压缩这一路的模型接口：按选择造接口（接口与模型成对——摘要要复用前缀缓存，
/// 沿用本轮的接口调别家模型只会反复 400）。摘要不随会话的采样参数变：固定用
/// 默认温度、不开思考，它只要一段忠实的概述。解析不出（模型未注册、路由不通）
/// 不是整份配置的错：压缩沿用会话模型，留痕
pub(crate) fn compaction_api_for(
    catalog: &Catalog,
    selection: Option<&ModelSelection>,
) -> Option<Arc<dyn ModelApi>> {
    let selection = selection?;
    match catalog.resolve_selection(
        selection,
        crate::agent::config::AgentConfig::default().temperature,
        None,
        None,
    ) {
        Ok((_, _, api)) => Some(api),
        Err(error) => {
            tracing::warn!(error = %error, "压缩模型的路由解析不了，压缩沿用会话模型");
            None
        }
    }
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            catalog: Catalog::empty(),
            hooks: HookEngine::new(Vec::new()),
            max_sub_agents: 10,
            idle_timeout_secs: 300,
            context_limits: ContextLimits::default(),
            global_policy: ContextPolicy::default(),
            harness: HarnessConfigTable::default(),
            compaction_selection: None,
            compaction_api: None,
        }
    }
}

/// 快照的持有方式：读锁只护住「当前是哪个 Arc」，读到的内容永不原地改
pub type ConfigSnapshot = Arc<RwLock<Arc<RuntimeConfig>>>;

pub fn snapshot(config: RuntimeConfig) -> ConfigSnapshot {
    Arc::new(RwLock::new(Arc::new(config)))
}

/// 取当前快照（克隆 Arc，锁只在这一瞬间）
pub fn load(snapshot: &ConfigSnapshot) -> Arc<RuntimeConfig> {
    snapshot
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 配了压缩模型就按它自己的选择造接口；没配就是 None，压缩沿用会话模型
    #[test]
    fn compaction_api_follows_the_configured_selection_only() {
        use crate::agent::endpoints::declaration::test_model;
        use crate::agent::endpoints::{EndpointInfo, ModelSelectionPath};
        use wem_agent_core::model::EndpointConfig;

        let routed: Arc<dyn ModelApi> = Arc::new(
            wem_agent_core::model::api::chat::OpenaiCompletions::new(EndpointConfig::default()),
        );
        let factory = routed.clone();
        let catalog = Catalog::from_endpoints_with(
            vec![(
                EndpointConfig::default(),
                EndpointInfo {
                    models: vec![test_model("cheap-1", None)],
                    ..EndpointInfo::blank("mock")
                },
            )],
            Arc::new(move |_, _: &EndpointConfig| factory.clone()),
        )
        .expect("测试注册表");

        let selection = ModelSelection {
            path: ModelSelectionPath::Endpoint("mock".to_string()),
            model: "cheap-1".to_string(),
        };
        assert!(
            compaction_api_for(&catalog, Some(&selection)).is_some(),
            "配了就有模型接口"
        );
        assert!(
            compaction_api_for(&catalog, None).is_none(),
            "没配 compression.model 就不另造接口（沿用本轮）"
        );
    }

    fn config(version: usize) -> RuntimeConfig {
        RuntimeConfig {
            catalog: Catalog::from_endpoints(Vec::new()).expect("空端点表也应是合法注册表"),
            hooks: HookEngine::new(vec![]),
            max_sub_agents: version,
            idle_timeout_secs: version as u64,
            context_limits: ContextLimits::default(),
            global_policy: ContextPolicy::default(),
            harness: HarnessConfigTable::default(),
            compaction_selection: None,
            compaction_api: None,
        }
    }

    /// 热重载 = 一次替换：读的一方拿到的总是某一版的完整组合，
    /// 不会出现「新池上限 + 旧空闲超时」这种两次写之间的混搭
    #[test]
    fn reload_replaces_the_whole_snapshot_at_once() {
        let snap = snapshot(config(1));
        let reader = {
            let snap = snap.clone();
            std::thread::spawn(move || {
                let mut reads = 0usize;
                for _ in 0..2_000 {
                    let current = load(&snap);
                    // 同一版本的两种事实必须自洽：池上限与空闲超时来自同一份配置
                    assert_eq!(
                        current.max_sub_agents as u64, current.idle_timeout_secs,
                        "读到了跨版本的混搭组合"
                    );
                    reads += 1;
                }
                reads
            })
        };

        // 连续替换三次；每次都是构建好新值再一次写
        for version in 2..=4 {
            *snap.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(config(version));
        }
        let reads = reader.join().expect("读者线程不应 panic");
        assert_eq!(reads, 2_000, "每次读都成功且组合自洽");
    }

    /// 未替换前每次 load 返回同一个 Arc（同一版本的自洽组合）
    #[test]
    fn loads_before_a_reload_share_one_arc() {
        let snap = snapshot(config(1));
        let first = load(&snap);
        let second = load(&snap);
        assert!(Arc::ptr_eq(&first, &second), "同一版本应是同一个 Arc");
        *snap.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(config(2));
        let replaced = load(&snap);
        assert!(!Arc::ptr_eq(&first, &replaced), "替换后是新快照");
    }
}
