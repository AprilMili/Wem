//! 同步活下放到阻塞线程。

use super::error::AppError;

/// 同步的活挪到阻塞线程。知识库的扫盘与 sqlite、配置文件的读写都是同步调用，
/// 直接在 async worker 上跑会卡住同一个 worker 上别的连接的读写与定时器
pub(crate) async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| AppError::Internal(format!("阻塞任务异常退出: {error}")))?
}
