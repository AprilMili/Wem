//! 后台压缩任务 — 压缩线（compact_threshold）触发、与执行重叠的摘要请求
//!
//! 流程：快照消息（短锁 clone 后立即放锁，摘要全程不持任何锁）→ LLM 摘要
//! （网络等待，秒到分钟级）→ 结果经 ContextManager 的待应用槽交回，等下一个
//! step 边界（assemble 开头）应用。执行期间 loop 照常跑、消息照常写入消息历史——
//! 差量安全由 MessageFold.snapshot_len 保证（应用时快照之后新增的消息原样保留）。
//!
//! 生命周期挂会话级令牌（job.cancel）：轮级 abort 不取消——压缩是维护任务
//! 不属执行，已发出的请求跑完不浪费；会话销毁时 cancel。
//! 模型路由（`[agent].compaction.model` 优先、回退会话模型）在触发点完成
//!（ContextManager::schedule_compaction），本模块只管收活干活。

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use super::super::manager::DefaultContextManager;
use super::compact::SummaryRequest;
use super::compact::summarize;
use crate::agent::message::AgentMessage;

use wem_agent_core::model::ModelApi;

/// 后台压缩任务的全部依赖（触发点打包，spawn 带走）。
/// cm 不在这里——触发点（schedule_compaction）负责升格自我弱引用并 spawn
pub(crate) struct BackgroundCompactJob {
    pub(crate) api: Arc<dyn ModelApi>,
    /// 会话级取消令牌（destroy 时 cancel；轮级 abort 不碰）
    pub(crate) cancel: CancellationToken,
}

/// 任务体：快照 → 摘要（select 会话级取消）→ 结果入槽 / 失败复位。
/// 失败与取消都复位 in_flight——下次触发可再试（取消场景下会话已在销毁，
/// 复位只是保持状态一致，无实际后果）
pub(crate) async fn run(
    cm: Arc<DefaultContextManager>,
    job: BackgroundCompactJob,
    request: SummaryRequest,
    job_id: u64,
) {
    let (messages, prompt): (
        Vec<AgentMessage>,
        Arc<dyn crate::agent::sessions::prompt_text::AssemblyPrompt>,
    ) = cm.summary_snapshot().await;
    let result = tokio::select! {
        _ = job.cancel.cancelled() => None,
        r = summarize(
            &messages,
            Some(&request),
            job.api.as_ref(),
            request.keep_tail_messages,
            prompt.as_ref(),
        ) => Some(r),
    };
    cm.settle_summary(job_id, result.and_then(|r| r.ok())).await;
}
