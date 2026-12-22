//! 取接口：把目录里的一条交成这一轮用的 provider。
//!
//! 选哪一条是 resolve 的事；这里只管一条条目怎么变成 `ModelApi`：模板写进本轮采样
//! 参数、交给造法、套上端点的 id 与地址（自报家门要知道名字），路由的每个候选也走
//! 同一条构造，最后包成 `AutoRouteProvider`。

use std::sync::Arc;

use wem_agent_core::model::ModelApi;

use super::catalog::{Catalog, ModelEntry, ResolvedTurn};
use super::resolve::first_candidate;
use super::route::{AutoRouteProvider, Endpoint};
use super::selection::{ModelSelection, ModelSelectionPath};

impl Catalog {
    /// 这一轮交给内核的 provider 对象：模型 + 走哪一路一起定。
    ///
    /// - 显式点了模型名（裸名或 `<端点>/<模型>`）：目录里声明它的那个端点，包上它的
    ///   id（自报家门要知道名字）
    /// - 没点名：这一版的默认选择——固定端点只那一家，路由按列的顺序打包成
    ///   `AutoRouteProvider`（只包声明了这个模型的端点）
    ///
    /// 交了哪一家是装配的事——内核拿到的始终是一个 `ModelApi`
    pub fn resolve_turn(
        &self,
        model: &str,
        temperature: Option<f32>,
        thinking: Option<&str>,
        prompt_cache_key: Option<&str>,
    ) -> Result<ResolvedTurn, String> {
        // 显式点了模型名：按名字找声明它的那个端点
        if !model.trim().is_empty() {
            return self.resolve_by_model(model, temperature, thinking, prompt_cache_key);
        }
        // 没点模型名：走这一版的默认选择（`[agent].model` 解析出来的那一条）
        match self.default_selection.clone() {
            Some(selection) => {
                self.resolve_selection(&selection, temperature, thinking, prompt_cache_key)
            }
            None => self.resolve_by_model(model, temperature, thinking, prompt_cache_key),
        }
    }

    /// 按模型名交对象：声明该模型的端点，包上它的 id（自报家门要知道名字）
    fn resolve_by_model(
        &self,
        model: &str,
        temperature: Option<f32>,
        thinking: Option<&str>,
        prompt_cache_key: Option<&str>,
    ) -> Result<ResolvedTurn, String> {
        let entry = self.resolve(model)?;
        Ok(self.endpoint_api(entry, temperature, thinking, prompt_cache_key))
    }

    /// 按选择交对象：`Endpoint(id)` 固定那一家；`Route(name)` 打包成
    /// `AutoRouteProvider`（候选 = 路由列出的端点里声明了这个模型的那几家，顺序不变，
    /// 每家按自己声明的模型名发请求）
    pub(crate) fn resolve_selection(
        &self,
        selection: &ModelSelection,
        temperature: Option<f32>,
        thinking: Option<&str>,
        prompt_cache_key: Option<&str>,
    ) -> Result<ResolvedTurn, String> {
        let candidates = self.selection_candidates(selection)?;
        let primary = first_candidate(&candidates, selection.model.trim())?;
        match &selection.path {
            // 固定端点：交出去的就是那一家（endpoint 是端点 id）
            ModelSelectionPath::Endpoint(_) => {
                Ok(self.endpoint_api(primary, temperature, thinking, prompt_cache_key))
            }
            // 路由：每个候选各造一份接口，包成 AutoRouteProvider（endpoint 是路由名）
            ModelSelectionPath::Route(name) => {
                let mut routed: Vec<(String, Arc<dyn ModelApi>)> =
                    Vec::with_capacity(candidates.len());
                for &entry in &candidates {
                    let resolved =
                        self.endpoint_api(entry, temperature, thinking, prompt_cache_key);
                    routed.push((resolved.endpoint, resolved.api));
                }
                let api: Arc<dyn ModelApi> = Arc::new(AutoRouteProvider::new(routed));
                Ok(ResolvedTurn {
                    endpoint: name.clone(),
                    model: primary.model.clone(),
                    capabilities: primary.capabilities.clone(),
                    api,
                })
            }
        }
    }

    /// 一个条目交成这一轮的接口：模板写进本轮采样参数，交给造法，再套上端点的 id 与
    /// 地址（自报家门要知道名字）。固定端点、裸模型名与路由的每个候选都是这一份构造
    fn endpoint_api(
        &self,
        entry: &ModelEntry,
        temperature: Option<f32>,
        thinking: Option<&str>,
        prompt_cache_key: Option<&str>,
    ) -> ResolvedTurn {
        let config = entry
            .config
            .clone()
            .for_turn(entry.model.clone(), temperature, thinking)
            .with_prompt_cache_key(prompt_cache_key);
        let api: Arc<dyn ModelApi> = Arc::new(Endpoint {
            id: entry.info.id.clone(),
            base_url: entry.info.base_url.clone(),
            credential: entry.info.credential(),
            api: self.factory.build(entry.info.protocol, &config),
        });
        ResolvedTurn {
            endpoint: entry.info.id.clone(),
            model: entry.model.clone(),
            capabilities: entry.capabilities.clone(),
            api,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use wem_agent_core::model::{EndpointConfig, ModelApiFactory, ModelApiKind};

    /// 路由选择：候选 = 路由列出的端点里声明了这个模型的那几家（顺序不变），第一家
    /// 失败就换下一家，成功的那家报自己的名字
    #[tokio::test]
    async fn a_route_selection_yields_an_auto_route_over_its_endpoints_in_order() {
        let registry = Catalog::from_endpoints_with(
            vec![
                routed_endpoint("broken-one", "https://broken.invalid", &["m-a"]),
                routed_endpoint("healthy-one", "https://healthy.invalid", &["m-a"]),
            ],
            Arc::new(ByEndpoint),
        )
        .expect("registry");
        let routed = registry
            .with_routes(routes_auto(&["broken-one", "healthy-one"]))
            .with_default_selection(Some(ModelSelection {
                path: ModelSelectionPath::Route("auto".to_string()),
                model: "m-a".to_string(),
            }));
        let resolved = routed.resolve_turn("", None, None, None).expect("路由选择");
        assert_eq!(
            (resolved.endpoint.as_str(), resolved.model.as_str()),
            ("auto", "m-a")
        );
        // 第一家（broken-one）失败，按配置顺序换第二家（healthy-one）；
        // 交回的 endpoint 是路由名，真正服务的那一家由流自己带
        let stream = resolved
            .api
            .stream_generation("s", &[], &[])
            .await
            .expect("建流");
        assert_eq!(
            stream.endpoint(),
            Some("healthy-one"),
            "流要报出真正服务的那一家"
        );
        assert_eq!(stream.finish().await.unwrap().text, "hello");
    }

    /// 路由的候选里，没声明这个模型的端点直接跳过（不把别家的模型名发给它）：
    /// 第一家声明的是另一个模型，于是只造第二家的接口，轮到它
    #[tokio::test]
    async fn a_route_skips_endpoints_that_do_not_declare_the_model() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct Counting(Arc<AtomicUsize>);

        impl ModelApiFactory for Counting {
            fn build(&self, _: ModelApiKind, _: &EndpointConfig) -> Arc<dyn ModelApi> {
                self.0.fetch_add(1, Ordering::SeqCst);
                Arc::new(Stub(Ok("hello")))
            }
        }

        let builds = Arc::new(AtomicUsize::new(0));
        let registry = Catalog::from_endpoints_with(
            vec![
                routed_endpoint("other-model", "https://other.invalid", &["m-b"]),
                routed_endpoint("shared", "https://shared.invalid", &["m-a"]),
            ],
            Arc::new(Counting(builds.clone())),
        )
        .expect("registry");
        let routed = registry
            .with_routes(routes_auto(&["other-model", "shared"]))
            .with_default_selection(Some(ModelSelection {
                path: ModelSelectionPath::Route("auto".to_string()),
                model: "m-a".to_string(),
            }));
        let resolved = routed.resolve_turn("", None, None, None).expect("路由选择");
        assert_eq!(
            builds.load(Ordering::SeqCst),
            1,
            "没声明 m-a 的端点不该被造接口（那会把别家的模型名发给它）"
        );
        let stream = resolved
            .api
            .stream_generation("s", &[], &[])
            .await
            .expect("建流");
        assert_eq!(stream.endpoint(), Some("shared"));
    }

    /// 固定端点的选择：那家没声明这个模型就点名它（不悄悄换别家），有声明则交回的
    /// endpoint 就是那个端点 id
    #[tokio::test]
    async fn an_endpoint_selection_pins_that_endpoint_and_requires_its_declaration() {
        let registry = Catalog::from_endpoints_with(
            vec![
                routed_endpoint("openai", "https://openai.invalid", &["gpt-x"]),
                routed_endpoint("gateway", "https://gateway.invalid", &["gw-model"]),
            ],
            Arc::new(ByEndpoint),
        )
        .expect("registry");
        let pinned = registry
            .clone()
            .with_default_selection(Some(ModelSelection {
                path: ModelSelectionPath::Endpoint("gateway".to_string()),
                model: "gw-model".to_string(),
            }));
        let resolved = pinned.resolve_turn("", None, None, None).expect("端点选择");
        assert_eq!(
            (resolved.endpoint.as_str(), resolved.model.as_str()),
            ("gateway", "gw-model")
        );

        // 点名的端点没声明选中的模型：当场点名，不静默换别家
        let wrong = registry.with_default_selection(Some(ModelSelection {
            path: ModelSelectionPath::Endpoint("gateway".to_string()),
            model: "gpt-x".to_string(),
        }));
        let error = match wrong.resolve_turn("", None, None, None) {
            Ok(_) => panic!("点名的端点没声明选中的模型应报错"),
            Err(error) => error,
        };
        assert!(error.contains("gateway"), "{error}");
        assert!(error.contains("gpt-x"), "{error}");
        assert!(error.contains("gw-model"), "要点名它声明了什么：{error}");
    }
}
