//! server.info 的返回：对面是哪个构建、说的是哪一版协议。
//!
//! 两个客户端连上时对比自己的 protocol_version：不一致说明对方的协议语义不同，
//! 最常见的情形是本机还跑着一个没重启的旧 daemon。构建版本（git 短哈希 +
//! dirty 标记）分辨不了这件事，它只说明「这是哪一次编译」。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// server.info 的返回。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ServerInfo {
    /// 构建标识（git 短哈希 + dirty 标记）：只用于显示与排障，不参与兼容判定
    pub version: String,
    /// 协议语义版本（wire::jsonrpc::PROTOCOL_VERSION）：唯一的兼容判据，
    /// 不一致就不能连（对方是没重启的旧 daemon）。构建不同只记一条信息
    pub protocol_version: u32,
}

/// daemon.activity 的返回：此刻有多少活在跑。
///
/// 桌面端退出时用它决定「能不能把 daemon 一起收掉」：还有活在跑就得留着，
/// 否则正在执行的任务会连进程一起消失
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct DaemonActivityView {
    /// 有在途 Run、或名下有还在跑的后台任务的会话数
    pub running_sessions: usize,
    /// 在跑的后台任务数（含后台命令与长时间工具）
    pub running_tasks: usize,
}
