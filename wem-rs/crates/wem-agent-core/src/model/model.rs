//! Model：这一轮用的模型对象。

use std::sync::Arc;

use crate::model::api::ModelApi;
use crate::model::capabilities::ModelCapabilities;

/// 这一轮用的模型：叫什么、能做什么、怎么跟它说话。
///
/// 一个 Turn 内所有 Step 共用这一个对象；外部改模型只影响下一个 Turn。
/// 它不问这个模型由哪家提供、走哪个端点——那是业务的账。
#[derive(Clone)]
pub struct Model {
    pub name: String,
    /// 怎么跟它说话（三家报文实现之一）
    pub api: Arc<dyn ModelApi>,
    /// 它声明的能力（窗口、输出上限、模态…）
    pub capabilities: ModelCapabilities,
}
