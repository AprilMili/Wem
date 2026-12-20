//! 模型选择：`<endpoint>/<model-id>` 怎么读成「走哪一路 + 用哪个模型」。
//!
//! 全仓只有这一个解析入口：`[agent].model` 与 `[agent].compaction.model` 是同一种
//! 写法，不造第二种。

use std::collections::BTreeMap;

use crate::agent::catalog::model_settings::RouteConfig;

/// 解析后的选择：走哪一路 + 用哪个模型
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSelection {
    pub path: ModelSelectionPath,
    pub model: String,
}

/// 左边那一半指的是什么
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelSelectionPath {
    /// `[routes.<name>]`：包住一串端点，按顺序试
    Route(String),
    /// 端点 id：固定那一家
    Endpoint(String),
}

/// 把 `<endpoint>/<model-id>` 读成 [`ModelSelection`]。
///
/// 按第一个 `/` 切开；左边先查路由名、再查端点 id。查不到、缺 `/`、模型为空都点名
/// 报错——配置错不该静默退成「没配」
pub fn parse_model_selection(
    routes: &BTreeMap<String, RouteConfig>,
    endpoint_ids: &[String],
    raw: &str,
) -> Result<ModelSelection, String> {
    let Some((head, model)) = raw.split_once('/') else {
        return Err(format!(
            "模型选择 '{raw}' 缺 \"/\"：要写成 \"<端点或路由>/<模型>\"（例：\"openai/gpt-4o\" 或 \"auto/gpt-4o\"）"
        ));
    };
    let head = head.trim();
    let model = model.trim();
    if head.is_empty() {
        return Err(format!(
            "模型选择 '{raw}' 缺左边：要写成 \"<端点或路由>/<模型>\""
        ));
    }
    if model.is_empty() {
        return Err(format!(
            "模型选择 '{raw}' 缺模型名：要写成 \"{head}/<模型>\""
        ));
    }
    if let Some((name, _)) = routes.get_key_value(head) {
        return Ok(ModelSelection {
            path: ModelSelectionPath::Route(name.clone()),
            model: model.to_string(),
        });
    }
    if endpoint_ids.iter().any(|id| id == head) {
        return Ok(ModelSelection {
            path: ModelSelectionPath::Endpoint(head.to_string()),
            model: model.to_string(),
        });
    }
    let mut available: Vec<String> = routes.keys().cloned().collect();
    available.extend(endpoint_ids.iter().cloned());
    let available = if available.is_empty() {
        "（空：既没有路由也没有端点）".to_string()
    } else {
        available.join("、")
    };
    Err(format!("不认识的路由/端点：{head}，可用的是 {available}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routes(pairs: &[(&str, &[&str])]) -> BTreeMap<String, RouteConfig> {
        pairs
            .iter()
            .map(|(name, ids)| {
                (
                    name.to_string(),
                    RouteConfig {
                        endpoints: ids.iter().map(|id| id.to_string()).collect(),
                    },
                )
            })
            .collect()
    }

    fn endpoint_ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    /// 查不到的名字、缺 `/`、模型为空都点名报错；可用清单里路由与端点都在
    #[test]
    fn unknown_route_or_endpoint_is_named_in_the_error() {
        let routes = routes(&[("auto", &["openai"])]);
        let ids = endpoint_ids(&["openai", "gateway"]);

        let error =
            parse_model_selection(&routes, &ids, "nope/gpt-x").expect_err("不认识的名字要报错");
        assert!(error.contains("nope"), "{error}");
        assert!(error.contains("auto"), "要点名可用的路由：{error}");
        assert!(error.contains("gateway"), "要点名可用的端点：{error}");

        let missing_slash =
            parse_model_selection(&routes, &ids, "openai").expect_err("缺 / 要报错");
        assert!(missing_slash.contains("openai"), "{missing_slash}");
        assert!(missing_slash.contains('/'), "{missing_slash}");

        let empty_model =
            parse_model_selection(&routes, &ids, "openai/").expect_err("模型为空要报错");
        assert!(empty_model.contains("openai/"), "{empty_model}");
    }

    /// 左边是路由名时给出路由路径（路由名优先于同名的端点 id）
    #[test]
    fn a_route_selection_yields_its_route_name() {
        let routes = routes(&[("auto", &["openai", "gateway"])]);
        let ids = endpoint_ids(&["openai", "gateway"]);
        let selection = parse_model_selection(&routes, &ids, "auto/gpt-x").expect("路由名应能解析");
        assert_eq!(
            selection,
            ModelSelection {
                path: ModelSelectionPath::Route("auto".to_string()),
                model: "gpt-x".to_string(),
            }
        );
    }

    /// 左边是端点 id 时给出端点路径（固定那一家）
    #[test]
    fn an_endpoint_selection_pins_that_endpoint() {
        let routes = routes(&[("auto", &["openai", "gateway"])]);
        let ids = endpoint_ids(&["openai", "gateway"]);
        let selection =
            parse_model_selection(&routes, &ids, "gateway/gw-model").expect("端点 id 应能解析");
        assert_eq!(
            selection,
            ModelSelection {
                path: ModelSelectionPath::Endpoint("gateway".to_string()),
                model: "gw-model".to_string(),
            }
        );
    }
}
