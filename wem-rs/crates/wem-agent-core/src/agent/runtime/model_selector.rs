//! ModelSelector — 内核按身份问业务：这个 agent 这一轮用哪个模型；
//! 以及内核自带的唯一实现 FixedModel（Agent::set_model 用它换模型）。
//!
//! 路由表与「当前选的是哪个模型、什么采样参数」都是业务状态（从产品配置
//! 长出来、被 /model 改）；内核只按身份问一次。接口里不出现配置形状，
//! 与 EventSink / ToolRunner / BackgroundWork 同一套做法

use crate::model::{Model, ModelCapabilities};

/// 路由失败时仍要往下走的那一段事实：照请求的模型名组装与报错
pub struct ResolveFailure {
    /// 请求的模型名（空串落默认之后的名字）
    pub requested: String,
    /// 该模型声明的能力（失败路径里查不到就是 None：按全局默认窗口组装）
    pub capabilities: Option<ModelCapabilities>,
    /// 失败原因（模型未注册 / 端点不在了），原样给调用方留痕
    pub message: String,
}

pub trait ModelSelector: Send + Sync {
    /// 这个 agent 这一轮用哪个模型。主 agent 的键是空串（业务知道那是谁）
    fn resolve(&self, agent_id: &str) -> Result<Model, ResolveFailure>;
}

/// 永远交回同一个模型：Agent::set_model 的实现。换模型不必重装 agent——
/// 组件集里的选择器换成这一个，下一个 Turn 解析出来的就是它
pub struct FixedModel(pub Model);

impl ModelSelector for FixedModel {
    fn resolve(&self, _: &str) -> Result<Model, ResolveFailure> {
        Ok(self.0.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    /// 不问身份、永远成功：换上去的模型就是下一轮用的模型
    #[test]
    fn fixed_model_resolves_to_itself_for_any_agent() {
        let selector = FixedModel(Model {
            name: "fixed-1".into(),
            api: Arc::new(crate::tests::ScriptedProvider::new(Vec::new())),
            capabilities: crate::tests::test_capabilities(Some(64_000)),
        });
        for agent_id in ["", "sub-1"] {
            let Ok(model) = selector.resolve(agent_id) else {
                panic!("固定模型不会路由失败")
            };
            assert_eq!(model.name, "fixed-1");
            assert_eq!(model.capabilities.context_window, 64_000);
        }
    }
}
