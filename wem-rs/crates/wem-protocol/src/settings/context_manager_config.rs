//! 上下文管理器的配置：压缩线、保留尾部、压不动上限与环境层开关。
//!
//! 上下文管理器是产品里每个 agent 一份的有状态对象（装配、压缩、计量），这四个数
//! 是它的配置：出生时交给它的工厂，运行中经内核的 reconfigure 推给它（热重载）。
//! 工具声明的预算不在这里——那是内核每步解析工具表要的数，住在 [agent] 原位

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ContextManagerConfig {
    /// 压缩线：用量达到预算的这个比例就压缩——先机械压缩（瞬时），
    /// 仍超线再在后台起摘要，执行不停，下一个 step 边界接上
    pub compact_threshold: f32,

    /// 压缩保留尾部消息数（保证当前任务上下文完整）
    pub compact_keep_tail: usize,
    /// 压不动上限：连续 N 次压缩后用量仍超压缩线 → 警告并停止自动压缩
    pub compact_max_retries: usize,

    /// 环境层开关（子 agent 精简策略：关闭后不注入环境快照与更新）
    pub include_environment: bool,
}

impl Default for ContextManagerConfig {
    fn default() -> Self {
        Self {
            compact_threshold: 0.85,
            compact_keep_tail: 4,
            compact_max_retries: 2,
            include_environment: true,
        }
    }
}
