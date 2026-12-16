//! ModelRouter — 内核按身份问业务：这个 agent 这一轮用哪个模型、走哪个端点、哪种协议。
//!
//! 路由表与「当前选的是哪个模型、什么采样参数」都是业务状态（从产品配置
//! 长出来、被 /model 改）；内核只按身份问一次。接口里不出现配置形状，
//! 与 EventSink / ToolRunner / BackgroundWork 同一套做法

use std::sync::Arc;

use crate::agent::model::ModelCapabilities;
use crate::model_api::ModelApi;

/// 一轮固定的路由：Turn 内所有 Step 共用，外部改模型/端点只影响下一轮
pub struct TurnModel {
    /// 这一轮从哪个端点走（端点 id）
    pub endpoint: String,
    pub model: String,
    /// 这一轮实际要用的模型接口
    pub api: Arc<dyn ModelApi>,
    /// 这个模型声明的能力（窗口、输出上限、模态…）
    pub capabilities: ModelCapabilities,
}

/// 路由失败时仍要往下走的那一段事实：照请求的模型名组装与报错
pub struct RouteFailure {
    /// 请求的模型名（空串落默认之后的名字）
    pub requested: String,
    /// 该模型声明的能力（失败路径里查不到就是 None：按全局默认窗口组装）
    pub capabilities: Option<ModelCapabilities>,
    /// 失败原因（模型未注册 / 端点不在了），原样给调用方留痕
    pub message: String,
}

pub trait ModelRouter: Send + Sync {
    /// 这个 agent 这一轮用哪个模型。主 agent 的键是空串（业务知道那是谁）
    fn resolve(&self, agent_id: &str) -> Result<TurnModel, RouteFailure>;

    /// 容灾备选：主模型重试耗尽后切它一次。None = 没配备选或备选未注册
    ///
    /// 没有默认实现是有意的：不给实现，新增的 router 会静默失去容灾；
    /// 明确写一次 None 才说明「这一家确实没有备选」
    fn fallback(&self, agent_id: &str) -> Option<TurnModel>;
}
