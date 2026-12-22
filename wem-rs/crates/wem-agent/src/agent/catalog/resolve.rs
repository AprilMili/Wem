//! 名字怎么解析：写下来的模型名 → 目录里的那一条。
//!
//! 规则只有这一份：`<端点 id>/<模型>` 固定那家；裸模型名全目录唯一声明才成立，多命中
//! 点名各家；`[agent].model` 与压缩模型多认一条 `<路由名>/<模型>`，解析出来一定指到
//! 确定的端点或路由。候选（路由 / 选择）也在这里算：路由只取声明了这个模型的那几家。

use wem_agent_core::model::normalize_model;

use super::catalog::{Catalog, ModelEntry};
use super::declaration::EndpointInfo;
use super::selection::{ModelSelection, ModelSelectionPath};

impl Catalog {
    /// 模型引用（会话与子 agent 的 model、harness 配置、/model 清单）的唯一解析入口。
    ///
    /// - 空串：这一版的默认模型（`[agent].model` 的选择解析到的那条；没配就退第一个
    ///   注册的模型）
    /// - `<端点 id>/<模型>`：那个端点的这一条（模型 id 自带 `/` 时只有第一段当端点）
    /// - 裸模型名：全目录只有一家声明才用它；多家声明是歧义，点名各家让人写全名；
    ///   谁都没声明就是没注册
    ///
    /// 路由名不是端点：路由只写在 `[agent].model` 与 `[agent].compaction.model` 里
    ///（见 parse_selection），写到模型引用里的路由名当场点名
    pub fn resolve(&self, model: &str) -> Result<&ModelEntry, String> {
        let model = model.trim();
        if model.is_empty() {
            return self.resolve_default();
        }
        let normalized = normalize_model(model);
        if let Some((head, tail)) = normalized.split_once('/') {
            let head = head.trim();
            let tail = tail.trim();
            if self.is_endpoint(head) {
                if tail.is_empty() {
                    return Err(format!(
                        "模型选择 '{model}' 缺模型名：要写成 \"{head}/<模型>\""
                    ));
                }
                return self.resolve_in_endpoint(head, &normalize_model(tail), tail);
            }
            if self.routes.contains_key(head) {
                return Err(format!(
                    "'{head}' 是路由名：路由只写在 [agent].model 与 [agent].compaction.model 里，这里要写具体端点（\"<端点>/{tail}\"）"
                ));
            }
        }
        self.resolve_bare(model, &normalized)
    }

    /// 解析配置里的模型选择（`[agent].model`、`[agent].compaction.model`）：写法和
    /// resolve 同一套，多认一条 `<路由名>/<模型>`。
    ///
    /// 解析出来的选择一定是具体的：裸模型名落到声明它的那个端点（全目录唯一命中），
    /// 路由落到路由里第一个声明了这个模型的端点。所以 `[agent].model` 写全名、写裸名、
    /// 写路由三种写法最后都指到确定的端点与确定的模型名（声明的那个，带标注）
    pub fn parse_selection(&self, raw: &str) -> Result<ModelSelection, String> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err("模型选择是空的：要写成 \"<端点或路由>/<模型>\"".to_string());
        }
        if let Some((head, tail)) = raw.split_once('/') {
            let head = head.trim();
            let tail = tail.trim();
            if self.routes.contains_key(head) {
                if tail.is_empty() {
                    return Err(format!(
                        "模型选择 '{raw}' 缺模型名：要写成 \"{head}/<模型>\""
                    ));
                }
                let candidates = self.route_candidates(head, tail)?;
                let primary = first_candidate(&candidates, raw)?;
                return Ok(ModelSelection {
                    path: ModelSelectionPath::Route(head.to_string()),
                    model: primary.model.clone(),
                });
            }
        }
        match self.resolve(raw) {
            Ok(entry) => Ok(ModelSelection {
                path: ModelSelectionPath::Endpoint(entry.info.id.clone()),
                model: entry.model.clone(),
            }),
            Err(error) => Err(self.case_hint(raw, error)),
        }
    }

    /// 这一轮的模型引用解析出来的条目；模型的落点规则都在 resolve 里
    pub(super) fn resolve_default(&self) -> Result<&ModelEntry, String> {
        match &self.default_selection {
            Some(selection) => self.primary_candidate(selection),
            None => self.fallback_entry().ok_or_else(|| self.unknown_model("")),
        }
    }

    /// 一个模型写法在目录里落到哪些端点（自检用）：空串落这一版的默认选择（没配就退
    /// 第一个注册模型），固定端点就那一家，路由是声明了这个模型的候选（按列的顺序）。
    /// 写法与报错和 resolve / parse_selection 同一套
    pub fn selection_endpoints(&self, config_model: &str) -> Result<Vec<&EndpointInfo>, String> {
        if config_model.trim().is_empty() {
            return match &self.default_selection {
                Some(selection) => self.candidate_infos(selection),
                None => self
                    .fallback_entry()
                    .map(|entry| vec![&entry.info])
                    .ok_or_else(|| self.unknown_model("")),
            };
        }
        self.candidate_infos(&self.parse_selection(config_model)?)
    }

    /// 选择解出来的各家端点声明（顺序同候选）
    fn candidate_infos(&self, selection: &ModelSelection) -> Result<Vec<&EndpointInfo>, String> {
        Ok(self
            .selection_candidates(selection)?
            .into_iter()
            .map(|entry| &entry.info)
            .collect())
    }

    /// 固定在某个端点里找这一条；那家没声明就报错（列出它声明的模型）
    fn resolve_in_endpoint<'a>(
        &'a self,
        endpoint: &str,
        normalized: &str,
        written: &str,
    ) -> Result<&'a ModelEntry, String> {
        match self.lookup(endpoint, normalized) {
            Some(entry) => Ok(entry),
            None => Err(format!(
                "端点 '{endpoint}' 没声明模型 '{written}'（它声明的是：{}）",
                self.declared_models_of(endpoint)
            )),
        }
    }

    /// 裸模型名（可以自带 `/`，聚合商的 `vendor/model` 就是）：唯一命中才成立
    fn resolve_bare<'a>(
        &'a self,
        written: &str,
        normalized: &str,
    ) -> Result<&'a ModelEntry, String> {
        let declared = self.declaring_endpoints(normalized);
        match declared.as_slice() {
            [] => Err(self.unknown_model(written)),
            [only] => self
                .lookup(only, normalized)
                .ok_or_else(|| self.unknown_model(written)),
            _ => Err(format!(
                "模型 '{written}' 有多个端点声明（{}），请写 \"<端点>/{written}\" 指明用哪一家",
                declared.join("、")
            )),
        }
    }

    /// 一条选择在目录里的候选条目：固定端点只有它自己（那家得声明这个模型），路由是
    /// 路由里声明了这个模型的端点（按列的顺序）。第一个就是首选
    pub(super) fn selection_candidates<'a>(
        &'a self,
        selection: &ModelSelection,
    ) -> Result<Vec<&'a ModelEntry>, String> {
        let written = selection.model.trim();
        match &selection.path {
            ModelSelectionPath::Endpoint(id) => {
                self.endpoint_route(id)?;
                match self.lookup(id, &normalize_model(written)) {
                    Some(entry) => Ok(vec![entry]),
                    None => Err(format!(
                        "端点 '{id}' 没声明模型 '{written}'（它声明的是：{}）",
                        self.declared_models_of(id)
                    )),
                }
            }
            ModelSelectionPath::Route(name) => self.route_candidates(name, written),
        }
    }

    /// 一条路由在某个模型名下的候选端点：按路由列的顺序，没声明这个模型的端点跳过
    /// （failover 的含义就是「轮到声明它的那家」）。全都声明不了才报错，点名各家
    /// 声明了什么
    fn route_candidates<'a>(
        &'a self,
        name: &str,
        written: &str,
    ) -> Result<Vec<&'a ModelEntry>, String> {
        let route = self
            .routes
            .get(name)
            .ok_or_else(|| self.unknown_route(name))?;
        if route.endpoints.is_empty() {
            return Err(format!(
                "路由 '{name}' 没列端点：[routes.{name}].endpoints 至少写一个端点 id"
            ));
        }
        let normalized = normalize_model(written);
        let mut candidates = Vec::new();
        for id in &route.endpoints {
            let (_, info) = self.endpoint_route(id)?;
            if let Some(entry) = self.lookup(&info.id, &normalized) {
                candidates.push(entry);
            }
        }
        if candidates.is_empty() {
            let declared = route
                .endpoints
                .iter()
                .map(|id| format!("{id}：{}", self.declared_models_of(id)))
                .collect::<Vec<_>>()
                .join("；");
            return Err(format!(
                "路由 '{name}' 的端点都没有声明模型 '{written}'；各端点声明的是：{declared}"
            ));
        }
        Ok(candidates)
    }

    /// 选择的第一个候选（首选）：名字、能力与窗口都按它算——路由先试的就是它
    fn primary_candidate<'a>(
        &'a self,
        selection: &ModelSelection,
    ) -> Result<&'a ModelEntry, String> {
        let candidates = self.selection_candidates(selection)?;
        first_candidate(&candidates, selection.model.trim())
    }

    /// 左边既不是端点也不是路由时，看看是不是大小写对不上（最常见的写错）：把对得上
    /// 的那个名字点出来
    fn case_hint(&self, raw: &str, error: String) -> String {
        let Some((head, _)) = raw.split_once('/') else {
            return error;
        };
        let head = head.trim();
        // 左边本身就是端点或路由（只是那一家没声明这个模型）：原样报它声明的清单，
        // 不能换成「大小写对不上」
        if self.is_endpoint(head) || self.routes.contains_key(head) {
            return error;
        }
        let matched = self
            .endpoints
            .iter()
            .map(|(_, info)| info.id.as_str())
            .chain(self.routes.keys().map(String::as_str))
            .find(|name| name.eq_ignore_ascii_case(head));
        match matched {
            Some(name) => {
                format!("模型选择 '{raw}' 里的 '{head}' 大小写对不上：可用的是 '{name}'")
            }
            None => error,
        }
    }
}

/// 候选里的第一个。候选取自路由或选择，调用前已经确认至少有一个——走到空 vec 说明
/// 目录自身不一致
pub(super) fn first_candidate<'a>(
    candidates: &[&'a ModelEntry],
    written: &str,
) -> Result<&'a ModelEntry, String> {
    match candidates.first() {
        Some(entry) => Ok(*entry),
        None => Err(format!(
            "模型选择 '{written}' 没有可用的候选端点（目录不一致）"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::agent::catalog::declaration::test_model;

    /// 裸模型名与带端点前缀的全名都认；模型 id 自带 `/` 时前缀只按第一个 `/` 切；
    /// 端点没声明那个模型就点名它声明了什么
    #[test]
    fn resolve_accepts_bare_names_and_full_selections() {
        let registry = Catalog::from_endpoints(vec![
            (config(), info("GLM", vec![test_model("glm-5.3", None)])),
            (
                config(),
                info("openrouter", vec![test_model("vendor/model-x", None)]),
            ),
        ])
        .expect("registry");
        assert_eq!(
            registry.resolve("glm-5.3").map(|entry| entry.model()),
            Ok("glm-5.3"),
            "裸名唯一命中"
        );
        assert_eq!(
            registry.resolve("GLM/glm-5.3").map(|entry| entry.model()),
            Ok("glm-5.3"),
            "写全名"
        );
        assert_eq!(
            registry
                .resolve("openrouter/vendor/model-x")
                .map(|entry| entry.model()),
            Ok("vendor/model-x"),
            "模型 id 自带的 / 不当成分隔符"
        );
        assert_eq!(
            registry
                .resolve("vendor/model-x")
                .map(|entry| entry.model()),
            Ok("vendor/model-x"),
            "裸的带 / 模型名也能命中"
        );

        let error = resolve_error(registry.resolve("openrouter/glm-5.3"));
        assert!(error.contains("openrouter"), "{error}");
        assert!(error.contains("glm-5.3"), "{error}");
        assert!(error.contains("它声明的是"), "要点名它声明了什么：{error}");

        let error = resolve_error(registry.resolve("nope/glm-5.3"));
        assert!(error.contains("未注册"), "{error}");
        assert!(error.contains("GLM/glm-5.3"), "要点名列可用的模型：{error}");
    }

    /// 路由名只能写在全局默认选择里：写到模型引用里当场点名
    #[test]
    fn resolve_rejects_a_route_name_outside_the_global_selection() {
        let registry = Catalog::from_endpoints(vec![(
            config(),
            info("GLM", vec![test_model("glm-5.3", None)]),
        )])
        .expect("registry")
        .with_routes(routes_auto(&["GLM"]));
        let error = resolve_error(registry.resolve("auto/glm-5.3"));
        assert!(error.contains("路由名"), "{error}");
        assert!(error.contains("auto"), "{error}");
    }

    /// 归一后的模型名找得到同一条：带 `[1M]` 标注的模型写纯名也认，窗口与能力取声明的
    /// 那一份
    #[test]
    fn normalized_name_finds_model_and_context_budget_tokens() {
        let registry = Catalog::from_endpoints(vec![(
            config(),
            info("test", vec![test_model("deepseek-v4[1M]", Some(1_000_000))]),
        )])
        .expect("registry");
        let resolved = registry
            .resolve_turn("deepseek-v4", None, None, None)
            .expect("route");
        assert_eq!(resolved.model, "deepseek-v4[1M]");
        assert_eq!(
            registry.context_budget_tokens("deepseek-v4"),
            Some(1_000_000)
        );
        // 能力只读声明：窗口就是声明的那一份，没有「没写就 200k」的兜底
        let capabilities = registry.capabilities("deepseek-v4").expect("能力");
        assert_eq!(capabilities.context_window, 1_000_000);
        assert_eq!(capabilities.max_output, 8_192);
    }

    /// 路由里的端点全都没声明这个模型：点名路由、模型与各家声明了什么
    #[test]
    fn a_route_that_no_endpoint_declares_is_rejected_by_name() {
        let registry = Catalog::from_endpoints(vec![
            routed_endpoint("plain", "https://plain.invalid", &["m-b"]),
            routed_endpoint("empty", "https://empty.invalid", &[]),
        ])
        .expect("registry")
        .with_routes(routes_auto(&["plain", "empty"]));
        let error = match registry.parse_selection("auto/gpt-x") {
            Ok(_) => panic!("没有端点声明这个模型应报错"),
            Err(error) => error,
        };
        assert!(error.contains("auto"), "{error}");
        assert!(error.contains("gpt-x"), "{error}");
        assert!(error.contains("m-b"), "要点名各家声明了什么：{error}");
        assert!(error.contains("empty"), "{error}");
        assert!(error.contains("没有声明任何模型"), "{error}");
    }

    /// `[agent].model` 的解析：写全名固定那一家、写裸名落到声明它的那家、写路由落到
    /// 路由里第一个声明这个模型的端点
    #[test]
    fn parse_selection_lands_on_a_concrete_endpoint_or_route() {
        let registry = Catalog::from_endpoints(vec![
            routed_endpoint("official", "https://official.invalid", &["deepseek-v4"]),
            routed_endpoint(
                "gateway",
                "https://gateway.invalid",
                &["deepseek-v4", "glm-5.3"],
            ),
        ])
        .expect("registry")
        .with_routes(routes_auto(&["gateway", "official"]));

        assert_eq!(
            registry.parse_selection("official/deepseek-v4"),
            Ok(ModelSelection {
                path: ModelSelectionPath::Endpoint("official".into()),
                model: "deepseek-v4".into(),
            })
        );
        // 路由：首选按路由列的顺序，名字按首选声明的那个
        assert_eq!(
            registry.parse_selection("auto/deepseek-v4"),
            Ok(ModelSelection {
                path: ModelSelectionPath::Route("auto".into()),
                model: "deepseek-v4".into(),
            })
        );
        // 裸模型名多命中：注册时就报错（不等第一轮）
        let error = match registry.parse_selection("deepseek-v4") {
            Ok(_) => panic!("裸名多命中应报错"),
            Err(error) => error,
        };
        assert!(error.contains("official"), "{error}");
        assert!(error.contains("gateway"), "{error}");
        assert!(error.contains("请写"), "{error}");
    }

    /// 裸模型名全目录唯一命中：`[agent].model` 直接写它，落到声明它的那个端点
    #[test]
    fn parse_selection_resolves_a_unique_bare_name_to_its_endpoint() {
        let registry = Catalog::from_endpoints(vec![
            routed_endpoint("official", "https://official.invalid", &["deepseek-v4"]),
            routed_endpoint("gateway", "https://gateway.invalid", &["glm-5.3"]),
        ])
        .expect("registry");
        assert_eq!(
            registry.parse_selection("deepseek-v4"),
            Ok(ModelSelection {
                path: ModelSelectionPath::Endpoint("official".into()),
                model: "deepseek-v4".into(),
            })
        );
    }

    /// 左边既不是端点也不是路由：大小写对不上时把对得上的写法点出来
    #[test]
    fn parse_selection_hints_a_case_mismatch() {
        let registry = Catalog::from_endpoints(vec![routed_endpoint(
            "GLM",
            "https://glm.invalid",
            &["glm-5.3"],
        )])
        .expect("registry")
        .with_routes(routes_auto(&["GLM"]));
        let error = match registry.parse_selection("glm/glm-5.3") {
            Ok(_) => panic!("大小写对不上应报错"),
            Err(error) => error,
        };
        assert!(error.contains("大小写"), "{error}");
        assert!(error.contains("GLM"), "{error}");

        let error = match registry.parse_selection("AUTO/glm-5.3") {
            Ok(_) => panic!("大小写对不上应报错"),
            Err(error) => error,
        };
        assert!(error.contains("大小写"), "{error}");
        assert!(error.contains("auto"), "{error}");
    }

    /// 选择串带空白也认：整串与 "/" 两边都 trim，与 [agent].model 的解析同一口径
    #[test]
    fn selections_are_looked_up_with_whitespace_trimmed() {
        let registry = Catalog::from_endpoints(vec![(
            config(),
            info("GLM", vec![test_model("glm-5.3", None)]),
        )])
        .expect("registry");
        for raw in ["  glm-5.3  ", "GLM/glm-5.3", " GLM / glm-5.3 "] {
            assert_eq!(
                registry.resolve(raw).map(|entry| entry.model()),
                Ok("glm-5.3"),
                "{raw:?}"
            );
        }
        assert_eq!(
            registry
                .resolve_window(&crate::agent::config::AgentConfig {
                    model: "  glm-5.3  ".into(),
                    ..Default::default()
                })
                .model,
            "glm-5.3",
            "窗口查询用的也是去掉空白的名字"
        );
    }

    /// 自检用的端点清单：空串落默认选择（路由按列的顺序），固定端点只有那一家，
    /// 报错与解析同一句；没配默认选择时空串退第一个注册模型
    #[test]
    fn selection_endpoints_follow_the_default_selection_and_route_order() {
        let registry = Catalog::from_endpoints(vec![
            routed_endpoint("official", "https://official.invalid", &["deepseek-v4"]),
            routed_endpoint("gateway", "https://gateway.invalid", &["deepseek-v4"]),
        ])
        .expect("registry")
        .with_routes(routes_auto(&["gateway", "official"]))
        .with_default_selection(Some(ModelSelection {
            path: ModelSelectionPath::Route("auto".to_string()),
            model: "deepseek-v4".to_string(),
        }));
        let ids = |result: Result<Vec<&EndpointInfo>, String>| {
            result
                .expect("选择应能解析")
                .iter()
                .map(|info| info.id.clone())
                .collect::<Vec<_>>()
        };

        assert_eq!(
            ids(registry.selection_endpoints("")),
            vec!["gateway", "official"],
            "空串走默认选择的路由，按列的顺序"
        );
        assert_eq!(
            ids(registry.selection_endpoints("auto/deepseek-v4")),
            vec!["gateway", "official"]
        );
        assert_eq!(
            ids(registry.selection_endpoints("official/deepseek-v4")),
            vec!["official"],
            "固定端点只有那一家"
        );

        let error = registry
            .selection_endpoints("auto/gpt-x")
            .expect_err("没有端点声明这个模型应报错");
        assert!(error.contains("auto"), "{error}");
        assert!(error.contains("gpt-x"), "{error}");

        // 没配默认选择：空串退第一个注册模型
        let bare = Catalog::from_endpoints(vec![routed_endpoint(
            "only",
            "https://only.invalid",
            &["m"],
        )])
        .expect("registry");
        assert_eq!(ids(bare.selection_endpoints("")), vec!["only"]);
    }
}
