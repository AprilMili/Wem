//! 一条已装配的钩子（内核机制形状）。
//!
//! 配置文件的形状与 matcher 的语义（glob 与否）是业务的事：业务把配置翻成
//! 这一份，内核只按它分组、过滤、起进程——判定不命中就跳过，不解释为什么。

use std::sync::Arc;

use super::hook_event::HookEvent;

#[derive(Clone)]
pub struct Hook {
    pub event: HookEvent,
    /// 要执行的命令（stdin 收 JSON payload）
    pub command: String,
    /// 适用判定：这次调用的工具名（None = 事件本身不带工具名）是否命中本
    /// 钩子。None = 对所有同类调用生效
    pub applies: Option<Arc<dyn Fn(Option<&str>) -> bool + Send + Sync>>,
}
