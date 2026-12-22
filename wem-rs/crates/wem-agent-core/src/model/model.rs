//! Model：这一轮用的模型对象。

use std::sync::Arc;

use crate::model::model_api::ModelApi;
use crate::model::model_capabilities::ModelCapabilities;

/// 这一轮用的模型：叫什么、能做什么、怎么跟它说话。
///
/// 每个 step 边界经 ModelSelector 解析一次：选择器没变时拿到的是同一个接口
/// 对象；切模型、热重载供应商配置后从下一个 step 起换成新的。
/// 它不问这个模型由哪家提供、走哪个端点——那是业务的账。
#[derive(Clone)]
pub struct Model {
    pub name: String,
    /// 怎么跟它说话（三家报文实现之一）
    pub api: Arc<dyn ModelApi>,
    /// 它声明的能力（窗口、输出上限、模态…）
    pub capabilities: ModelCapabilities,
}
