//! ModelSelector — 内核按身份问业务：这个 agent 这一轮用哪个模型。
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
