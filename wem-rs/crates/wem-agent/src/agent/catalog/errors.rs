//! 报错文案：模型名查不到、端点或路由找不到、缺了能力项时怎么说清。
//!
//! 文案是产品的一部分：点名写的是什么、点名列可用的清单、点名缺的是哪一项，只在这里
//! 写一次。判断「有没有」不在这里（在 catalog 的索引与 resolve 的规则里）。

use wem_agent_core::model::{EndpointConfig, ModelCapabilities};

use super::catalog::Catalog;
use super::declaration::EndpointInfo;

impl Catalog {
    /// 模型名查不到时的报错：点名输入并列出可用的模型；一个模型都没有时说清下一步
    /// 该在哪儿配
    pub(super) fn unknown_model(&self, model: &str) -> String {
        let available = self.list_models();
        if available.is_empty() {
            return "配置里还没有可用模型：先在 [agent].endpoints 里给端点声明模型（要带 capabilities）"
                .to_string();
        }
        format!(
            "模型 '{}' 未注册（没有端点声明它）；可用的模型：{}",
            model.trim(),
            available.join("、")
        )
    }

    /// 这个端点声明的模型名（报错里说清它有什么）
    pub(super) fn declared_models_of(&self, endpoint: &str) -> String {
        self.endpoints
            .iter()
            .find(|(_, info)| info.id == endpoint)
            .map(|(_, info)| declared_models(info))
            .unwrap_or_else(|| "没有声明任何模型".to_string())
    }

    /// 按端点 id 找注册的端点（找不到时点名可用的端点。这里要的是端点，不是路由——
    /// 路由候选里写了另一个路由的名字时，不能回一句「可用的是 auto」）
    pub(super) fn endpoint_route(
        &self,
        id: &str,
    ) -> Result<&(EndpointConfig, EndpointInfo), String> {
        self.endpoints
            .iter()
            .find(|(_, info)| info.id == id)
            .ok_or_else(|| {
                let ids = self.provider_ids();
                if ids.is_empty() {
                    format!("端点 '{id}' 不存在（配置里一个端点也没有）")
                } else {
                    format!("端点 '{id}' 不存在；可用的端点是：{}", ids.join("、"))
                }
            })
    }

    pub(super) fn unknown_route(&self, name: &str) -> String {
        let routes: Vec<String> = self.routes.keys().cloned().collect();
        if routes.is_empty() {
            format!("不认识的路由：{name}（[routes] 是空的）")
        } else {
            format!("不认识的路由：{name}；可用的路由是：{}", routes.join("、"))
        }
    }
}

/// 一个端点声明的模型名（原样，不归一）：报错里点名它声明了什么
fn declared_models(info: &EndpointInfo) -> String {
    if info.models.is_empty() {
        "没有声明任何模型".to_string()
    } else {
        info.models
            .iter()
            .map(|declared| declared.id())
            .collect::<Vec<_>>()
            .join("、")
    }
}

/// 能力里不能缺的项：窗口与输出上限必须写正数（窗口 0 = 什么都装不下，输出 0 =
/// 发不出请求）；不满足就点名是哪一项，不用默认值补齐
pub(super) fn missing_capability(capabilities: &ModelCapabilities) -> Vec<&'static str> {
    let mut missing = Vec::new();
    if capabilities.context_window == 0 {
        missing.push("context_window");
    }
    if capabilities.max_output == 0 {
        missing.push("max_output");
    }
    missing
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use crate::agent::catalog::declaration::test_model;

    /// 查不到的模型：点名输入并列出可用的模型；一个模型都没有时说清下一步去哪配
    #[test]
    fn an_unknown_model_names_the_available_ones() {
        let registry = Catalog::from_endpoints(vec![(
            config(),
            info("GLM", vec![test_model("glm-5.3", None)]),
        )])
        .expect("registry");
        let error = match registry.resolve_turn("nope", None, None, None) {
            Ok(_) => panic!("未注册的模型应报错"),
            Err(error) => error,
        };
        assert!(error.contains("nope"), "{error}");
        assert!(error.contains("GLM/glm-5.3"), "要点名列可用的模型：{error}");

        let error = match Catalog::empty().resolve_turn("", None, None, None) {
            Ok(_) => panic!("空目录解析不了模型"),
            Err(error) => error,
        };
        assert!(error.contains("endpoints"), "空目录要说清下一步：{error}");
    }
}
