//! Run 的终态事实：一轮跑完后的落定记录（结局、错误、时刻）。
//!
//! 由循环产生（完成 / 取消 / 失败三个收口各写一份），经 `RunRecorder::run_ended`
//! 交给业务落消息记录；它不进入模型上下文。字段名与序列化形状是持久形状的
//! 一部分（出线那份在 wem-protocol，由 daemon 投影）。

use serde::{Deserialize, Serialize};

/// 一轮 Run 的终态类别。它记录事实，不进入模型上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Completed,
    Cancelled,
    Failed,
}

/// 一轮 Run 的终态事实。字段名与
/// 序列化形状是持久形状的一部分（出线那份在 wem-protocol，由 daemon 投影）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunEnded {
    pub outcome: RunOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub at: String,
}
