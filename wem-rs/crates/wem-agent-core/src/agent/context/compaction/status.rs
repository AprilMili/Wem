//! 后台压缩的状态：有没有摘要任务在跑、有没有就绪结果等 Step 边界应用。
//!
//! 这一枚标记只说「跑没跑」；代际、在途任务 ID、待应用结果这些真实状态在
//! CompactState（见 context/manager.rs）。出线的形状由 daemon 投影。

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompactStatus {
    /// 无压缩活动
    #[default]
    Idle,
    /// 后台摘要请求进行中（执行不停）
    Running,
    /// 摘要完成，等待下一个 step 边界应用
    Pending,
}
