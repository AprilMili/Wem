//! CatalogSnapshot — 模型目录的一版快照：目录、压缩模型的选择与接口。
//!
//! 热重载 = 构建好新的快照再一次换掉；读的一方拿到的是同一个 Arc，
//! 「新目录 + 旧压缩接口」这种半新半旧的组合在结构上不存在。
//! 产品设置（额度、钩子、harness）不在这里，在 sessions::settings。

use std::sync::{Arc, RwLock};

use wem_agent_core::model::ModelApi;

use crate::agent::catalog::{Catalog, ModelSelection, ModelSettings};

/// 一次替换的全部内容：改配置就是换这一整份
#[derive(Clone)]
pub struct CatalogSnapshot {
    pub catalog: Catalog,
    /// 压缩这一路的选择（`[agent].compaction.model` 解析出来的）；None = 沿用会话模型
    pub compaction_selection: Option<ModelSelection>,
    /// 压缩这一路的模型接口：选择解析出来后顺手造好（接口与模型成对，摘要要复用
    /// 前缀缓存）。每次触发时读，热重载即生效；None = 沿用会话模型
    pub compaction_api: Option<Arc<dyn ModelApi>>,
}

impl CatalogSnapshot {
    /// 从模型设置造一版快照：目录与压缩选择一起解析，任一步失败整份不成立。
    /// 热重载与独立装配都从这里走，两边算出的快照才是同一个形状
    pub fn build(settings: &ModelSettings) -> Result<Self, String> {
        let catalog = crate::agent::catalog::build_catalog(settings)?;
        let compaction_selection =
            compaction_selection(&catalog, settings.compaction.model.as_deref())?;
        let compaction_api = compaction_api_for(&catalog, compaction_selection.as_ref())?;
        Ok(Self {
            catalog,
            compaction_selection,
            compaction_api,
        })
    }

    /// 供应商目录建不出来时的启动兜底：未配置供应商不致命，内核照常服务，
    /// 配好供应商后热重载即生效。空目录里没有端点与路由，压缩模型选择便无从解析——
    /// 没配是 None（合法），配了就是一条当下用不了的配置：与 build 走同一条解析报
    /// 同一条错，不悄悄当没配
    pub fn with_empty_catalog(settings: &ModelSettings) -> Result<Self, String> {
        compaction_selection(&Catalog::empty(), settings.compaction.model.as_deref())?;
        Ok(Self::default())
    }
}

impl Default for CatalogSnapshot {
    fn default() -> Self {
        Self {
            catalog: Catalog::empty(),
            compaction_selection: None,
            compaction_api: None,
        }
    }
}

/// 压缩模型写没写：空串等于没写（与 [agent].model 同一口径）
fn configured_compaction_model(raw: Option<&str>) -> Option<&str> {
    raw.map(str::trim).filter(|raw| !raw.is_empty())
}

/// 压缩这一路的选择：没写（或写了空串）就是 None（沿用会话模型）；写法与
/// `[agent].model` 同一套（parse_selection），校验也是同一档：写错在注册（启动装配、
/// 写盘、热重载）就点名键与原因报出来——压缩是用户点名的一路，配了却没生效不能
/// 悄悄降级成沿用会话模型
fn compaction_selection(
    catalog: &Catalog,
    raw: Option<&str>,
) -> Result<Option<ModelSelection>, String> {
    let Some(raw) = configured_compaction_model(raw) else {
        return Ok(None);
    };
    catalog
        .parse_selection(raw)
        .map(Some)
        .map_err(|error| format!("[agent].compaction.model = \"{raw}\" 无效：{error}"))
}

/// 压缩这一路的模型接口：按选择造接口（接口与模型成对——摘要要复用前缀缓存，
/// 沿用本轮的接口调别家模型只会反复 400）。摘要不随会话的采样参数变：固定用
/// 默认温度、不开思考，它只要一段忠实的概述。选择在解析时已经校验过，走到这里解不
/// 出来就是目录自身不一致：报错，不悄悄退成沿用会话模型
pub(crate) fn compaction_api_for(
    catalog: &Catalog,
    selection: Option<&ModelSelection>,
) -> Result<Option<Arc<dyn ModelApi>>, String> {
    let Some(selection) = selection else {
        return Ok(None);
    };
    let resolved = catalog
        .resolve_selection(
            selection,
            crate::agent::config::AgentConfig::default().temperature,
            None,
            None,
        )
        .map_err(|error| format!("[agent].compaction.model 无效：{error}"))?;
    Ok(Some(resolved.api))
}

/// 快照的持有方式：读锁只护住「当前是哪个 Arc」，读到的内容永不原地改
pub type CatalogHandle = Arc<RwLock<Arc<CatalogSnapshot>>>;

pub fn handle(snapshot: CatalogSnapshot) -> CatalogHandle {
    Arc::new(RwLock::new(Arc::new(snapshot)))
}

/// 取当前快照（克隆 Arc，锁只在这一瞬间）
pub fn load(handle: &CatalogHandle) -> Arc<CatalogSnapshot> {
    handle
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

/// 整份换掉：读的一方要么全旧、要么全新
pub fn replace(handle: &CatalogHandle, snapshot: CatalogSnapshot) {
    *handle.write().unwrap_or_else(|error| error.into_inner()) = Arc::new(snapshot);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 配了压缩模型就按它自己的选择造接口；没配就是 None，压缩沿用会话模型
    #[test]
    fn compaction_api_follows_the_configured_selection_only() {
        use crate::agent::catalog::declaration::test_model;
        use crate::agent::catalog::{EndpointInfo, ModelSelectionPath};
        use wem_agent_core::model::EndpointConfig;

        let routed: Arc<dyn ModelApi> = Arc::new(
            wem_agent_core::model::model_api::chat::OpenaiCompletions::new(
                EndpointConfig::default(),
            ),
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
            compaction_api_for(&catalog, Some(&selection))
                .expect("目录一致")
                .is_some(),
            "配了就有模型接口"
        );
        assert!(
            compaction_api_for(&catalog, None)
                .expect("没配不该出错")
                .is_none(),
            "没配 compaction.model 就不另造接口（沿用本轮）"
        );
    }

    /// 压缩模型写错与 `[agent].model` 同一档：注册当场报错并点名键与原因，不带病启动；
    /// 空串等于没配；合法的选择按它自己的选择造接口
    #[test]
    fn a_malformed_compaction_selection_is_rejected_by_key() {
        use crate::agent::catalog::ModelSelectionPath;
        use crate::agent::catalog::declaration::{EndpointInfo, test_model};
        use crate::agent::catalog::model_settings::ModelSettings;
        use wem_agent_core::model::ModelApiKind;

        let mut settings = ModelSettings::default();
        settings.endpoints = vec![EndpointInfo {
            id: "glm".into(),
            name: "GLM".into(),
            base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
            protocol: ModelApiKind::Chat,
            models: vec![test_model("glm-5.3", None)],
            ..EndpointInfo::blank("glm")
        }];

        // 端点没声明这个模型：注册期报错，点名键与原因
        settings.compaction.model = Some("glm/nope-model".into());
        let error = match CatalogSnapshot::build(&settings) {
            Ok(_) => panic!("写错的压缩模型应报错"),
            Err(error) => error,
        };
        assert!(error.contains("[agent].compaction.model"), "{error}");
        assert!(error.contains("glm/nope-model"), "{error}");
        assert!(error.contains("没声明模型"), "{error}");

        // 空目录兜底路径同一口径：配了就报错，没配/空串才是合法的 None
        assert!(
            CatalogSnapshot::with_empty_catalog(&settings).is_err(),
            "没有目录时配了压缩模型也要报错"
        );
        settings.compaction.model = None;
        let empty = CatalogSnapshot::with_empty_catalog(&settings).expect("没配压缩模型合法");
        assert!(empty.compaction_selection.is_none());
        assert!(empty.compaction_api.is_none());

        // 裸模型名与显式选择串是同一套写法：全目录唯一命中就认
        settings.compaction.model = Some("glm-5.3".into());
        let snapshot = CatalogSnapshot::build(&settings).expect("裸名唯一命中应认");
        assert_eq!(
            snapshot.compaction_selection,
            Some(ModelSelection {
                path: ModelSelectionPath::Endpoint("glm".into()),
                model: "glm-5.3".into(),
            }),
            "压缩选择解析成具体的端点"
        );
        assert!(snapshot.compaction_api.is_some());

        // 空串与没写同义：不出错，也不另造接口
        settings.compaction.model = Some("  ".into());
        let snapshot = CatalogSnapshot::build(&settings).expect("空串等于没配");
        assert!(snapshot.compaction_selection.is_none());
        assert!(
            CatalogSnapshot::with_empty_catalog(&settings)
                .expect("空串等于没配")
                .compaction_selection
                .is_none()
        );
    }

    /// 未替换前每次 load 返回同一个 Arc（同一版本的自洽组合），替换后是新快照
    #[test]
    fn load_shares_one_arc_until_replaced() {
        let handle = handle(CatalogSnapshot::default());
        let first = load(&handle);
        let second = load(&handle);
        assert!(Arc::ptr_eq(&first, &second), "同一版本应是同一个 Arc");
        replace(&handle, CatalogSnapshot::default());
        let replaced = load(&handle);
        assert!(!Arc::ptr_eq(&first, &replaced), "替换后是新快照");
    }

    /// 热重载期间读者拿到的永远是某一版的完整快照：不会出现「目录是新的、
    /// 压缩接口是旧的」这种两次写之间的混搭。replace 每次装的是一份新克隆，
    /// 版本不能按 Arc 认，按内容认：目录的端点、压缩选择、压缩接口三样同属一版
    #[test]
    fn readers_never_see_a_half_replaced_snapshot() {
        use crate::agent::catalog::declaration::test_model;
        use crate::agent::catalog::{EndpointInfo, ModelSelectionPath};
        use wem_agent_core::model::EndpointConfig;

        let catalog = Catalog::from_endpoints(vec![(
            EndpointConfig::default(),
            EndpointInfo {
                models: vec![test_model("cheap-1", None)],
                ..EndpointInfo::blank("mock")
            },
        )])
        .expect("测试注册表");
        let selection = ModelSelection {
            path: ModelSelectionPath::Endpoint("mock".to_string()),
            model: "cheap-1".to_string(),
        };
        let compaction_api = compaction_api_for(&catalog, Some(&selection)).expect("目录一致");
        assert!(
            compaction_api.is_some(),
            "旧版要带压缩接口，否则两版的区别只剩选择"
        );
        let old = Arc::new(CatalogSnapshot {
            catalog,
            compaction_selection: Some(selection),
            compaction_api,
        });
        let new = Arc::new(CatalogSnapshot::default());
        let handle: CatalogHandle = Arc::new(RwLock::new(old.clone()));
        let reader = {
            let handle = handle.clone();
            let (old, new) = (old.clone(), new.clone());
            std::thread::spawn(move || {
                for _ in 0..2_000 {
                    let current = load(&handle);
                    assert!(
                        is_same_version(&current, &old) || is_same_version(&current, &new),
                        "读到了不属于任何一版的快照"
                    );
                }
            })
        };
        for _ in 0..500 {
            replace(&handle, (*new).clone());
            replace(&handle, (*old).clone());
        }
        reader.join().expect("读者线程不应 panic");
    }

    /// 三样是否都来自同一版：目录的端点、压缩选择、压缩接口（接口按 Arc 认）
    fn is_same_version(seen: &CatalogSnapshot, version: &CatalogSnapshot) -> bool {
        seen.catalog.provider_ids() == version.catalog.provider_ids()
            && seen.compaction_selection == version.compaction_selection
            && match (&seen.compaction_api, &version.compaction_api) {
                (Some(seen), Some(version)) => Arc::ptr_eq(seen, version),
                (None, None) => true,
                _ => false,
            }
    }
}
