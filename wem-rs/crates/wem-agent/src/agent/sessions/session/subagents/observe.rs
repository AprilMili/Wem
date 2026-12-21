//! 成员一轮结束的收尾：订阅成员自己的事件流，RunSettled 到了就回待机、落库、通知主 agent。
//!
//! 收尾按 outcome 分工，一轮只收一次：取消的那一轮归取消方（打断、释放、销毁各自落
//! 状态），完成与失败归这里。队列续跑（一轮异常退出后 core 接着起的那一轮）同样发
//! RunSettled，所以也被盖住。内核不回调业务——它只发事件。

use std::collections::HashMap;

use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use wem_agent_core::agent::events::AgentUpdate;
use wem_agent_core::agent::events::event_stream::{AgentEventStream, SequencedUpdate};

use super::*;
use crate::agent::runtime::{ContextHandle, RunOutcome};
use crate::agent::sessions::notice_bus::SubAgentState;
use crate::agent::sessions::tool_surface::RETURN_CHANNEL;

// ─── 一轮的事实 ────────────────────────────────────────────────────

/// 一轮结束时的全部事实：结局、失败原因（Error 事件给的）、这一轮有没有把结果交回主 agent
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SettledRun {
    pub outcome: RunOutcome,
    pub reason: Option<String>,
    pub reported: bool,
}

/// 把成员事件流上的更新累积成「这一轮」的事实。纯数据，单测不必起 runtime。
///
/// 「汇报过」从事件流上看：send_to_main 那一次调用成功结束就算。不读运行时里的标记——
/// 那个标记在新一轮起跑时清零，续跑紧接着起的话，收尾读到的已经是下一轮的
#[derive(Default)]
pub(super) struct RunTracker {
    /// 进行中的工具调用：id → 名字（ToolCallEnd 不带名字，按 id 回查）
    calls: HashMap<String, String>,
    reported: bool,
    reason: Option<String>,
}

impl RunTracker {
    /// 喂一条更新；一轮落定时交出这一轮的事实并清空累积
    pub(super) fn push(&mut self, update: &AgentUpdate) -> Option<SettledRun> {
        use AgentUpdate::*;
        match update {
            ToolCallBegin { id, name, .. } => {
                self.calls.insert(id.clone(), name.clone());
            }
            ToolCallEnd { id, is_error, .. } => {
                let is_report = self
                    .calls
                    .get(id)
                    .is_some_and(|name| name == RETURN_CHANNEL);
                if is_report && !*is_error {
                    self.reported = true;
                }
                self.calls.remove(id);
            }
            Error { message } => self.reason = Some(message.clone()),
            RunSettled { outcome } => {
                self.calls.clear();
                return Some(SettledRun {
                    outcome: *outcome,
                    reason: self.reason.take(),
                    reported: std::mem::take(&mut self.reported),
                });
            }
            _ => {}
        }
        None
    }
}

/// 等成员的下一轮落定。先订阅、再做会改变它的事（取消）：判忙到取消之间那一轮可能
/// 自己结束，后订阅就漏掉它的 RunSettled，等的人就永远等下去
pub(super) struct SettlementWatch {
    rx: broadcast::Receiver<SequencedUpdate>,
}

impl SettlementWatch {
    pub(super) fn subscribe(stream: &AgentEventStream) -> Self {
        Self {
            rx: stream.subscribe(),
        }
    }

    /// 下一条 RunSettled 的结局。流关闭（会话销毁）就等不到了，交回 None
    /// 落后时也可能等不到：收口信号被挤掉、而运行时已经不忙，这一轮其实已经结束，
    /// 再等只能是下一轮的——也交回 None
    pub(super) async fn next_outcome(
        &mut self,
        runtime: &Arc<Mutex<AgentRuntime>>,
    ) -> Option<RunOutcome> {
        loop {
            match self.rx.recv().await {
                Ok(event) => {
                    if let AgentUpdate::RunSettled { outcome } = event.update {
                        return Some(outcome);
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    if !runtime.lock().await.is_busy() {
                        return None;
                    }
                }
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    }
}

/// 摘要 = 最后一条 assistant 文本的尾部（没有则提示无输出）
async fn last_assistant_text(context: &ContextHandle) -> String {
    let messages = context.messages().await;
    messages
        .iter()
        .rev()
        .find(|message| message.kind() == &MessageKind::Assistant)
        .and_then(|message| message.text_content().map(str::to_string))
        .map(|text| crate::text::truncate_chars(text.trim(), 400))
        .unwrap_or_else(|| "(无文本输出)".into())
}

// ─── 观察任务与收尾 ────────────────────────────────────────────────

impl Session {
    /// 起成员的观察任务：随 observer_cancel 停（释放），也随 session_cancel 停（销毁）。
    /// 持 Weak：会话的生死不由成员的观察任务决定
    pub(super) fn observe_member(
        self: &Arc<Self>,
        agent_id: String,
        stream: AgentEventStream,
        cancel: CancellationToken,
    ) {
        let session = Arc::downgrade(self);
        let session_cancel = self.session_cancel.clone();
        tokio::spawn(async move {
            let mut events = stream.subscribe();
            let mut tracker = RunTracker::default();
            loop {
                let event = tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = session_cancel.cancelled() => break,
                    event = events.recv() => match event {
                        Ok(event) => event,
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    },
                };
                let Some(settled) = tracker.push(&event.update) else {
                    continue;
                };
                // 取消的那一轮归取消方收尾：打断、释放、销毁各自落状态
                if settled.outcome == RunOutcome::Cancelled {
                    continue;
                }
                let Some(session) = session.upgrade() else {
                    break;
                };
                // 与通知泵同一条纪律：一次收尾 panic 只影响这一轮，观察任务继续活着
                let result = futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(
                    session.settle_member_run(&agent_id, settled),
                ))
                .await;
                if let Err(payload) = result {
                    tracing::error!(
                        agent = %agent_id,
                        reason = %crate::agent::runtime::error::panic_message(&payload),
                        "成员收尾 panic：已隔离，观察任务继续"
                    );
                }
            }
        });
    }

    /// 一轮结束（完成 / 失败）的收尾：回待机、落库、通知主 agent。
    ///
    /// 拿不到租约（会话正在关）就放弃：destroy 路径把成员行与记录一并删，
    /// 重启后陈旧的 running 行由 recover_interrupted 收拾
    pub(super) async fn settle_member_run(self: &Arc<Self>, agent_id: &str, settled: SettledRun) {
        let Some(_lease) = self.work_lease().await else {
            return;
        };
        let Some(entry) = self
            .sub_agents
            .get(agent_id)
            .map(|entry| entry.value().clone())
        else {
            return;
        };
        let runtime = {
            let entry = entry.lock().await;
            let Some(runtime) = entry.runtime.clone() else {
                return;
            };
            runtime
        };
        // 读消息账有 await，放在锁外；之后重新取锁
        let context = runtime.lock().await.context_handle();
        let summary = last_assistant_text(&context).await;
        let failed = matches!(settled.outcome, RunOutcome::Failed);
        let unreported_failure = failed && !settled.reported;
        // 失败路径先发 Error 再发 RunSettled（loop_runner 的 settle_failed），原因通常都在；
        // 没有时如实写下，不编一个
        let reason = settled
            .reason
            .clone()
            .unwrap_or_else(|| "（失败前没有留下原因）".to_string());
        let outcome_summary = if failed {
            crate::text::truncate_chars(&format!("失败：{reason}\n{summary}"), 1_000)
        } else {
            summary.clone()
        };

        let mut entry = entry.lock().await;
        let mut rt = runtime.lock().await;
        // 释放进行中：成员要走了，它的行由释放写成 released。这里若再写 idle，落库
        // 顺序一颠倒，一个已释放的成员重启后会被当成休眠成员恢复。取消进行中不跳过：
        // 那一轮若自己跑完，仍归这里收尾
        if entry.transition == Some(AgentTransition::Release) {
            return;
        }
        entry.last_active = std::time::Instant::now();
        // 续跑已经起了（队列里还有输入时 core 接着起的那一轮）：状态与落库归那一轮的收尾，
        // 这里只补主 agent 等着的结果
        let continued = rt.is_busy();
        if !continued {
            // 执行收尾停在 Settled / Error，子 agent 的常态是待机：覆盖回 Idle
            rt.set_state(AgentRunState::Idle);
            if let Some(db) = self.deps.db.as_ref() {
                crate::repo::agent_repo::update_status(
                    db,
                    agent_id,
                    AgentRunState::Idle.as_str(),
                    &outcome_summary,
                );
            }
        }
        drop(rt);
        drop(entry);
        if !continued {
            self.signal_metadata();
        }
        if unreported_failure {
            self.notify_sub_agent_state(agent_id, SubAgentState::Failed { reason, summary })
                .await;
        } else if !failed && !continued {
            self.notify_sub_agent_state(agent_id, SubAgentState::Standby { summary })
                .await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn begin(id: &str, name: &str) -> AgentUpdate {
        AgentUpdate::ToolCallBegin {
            id: id.into(),
            name: name.into(),
            args: serde_json::Value::Null,
        }
    }

    fn end(id: &str, is_error: bool) -> AgentUpdate {
        AgentUpdate::ToolCallEnd {
            id: id.into(),
            result_summary: String::new(),
            summary: String::new(),
            is_error,
        }
    }

    fn settled(outcome: RunOutcome) -> AgentUpdate {
        AgentUpdate::RunSettled { outcome }
    }

    /// 成功的 send_to_main 算这一轮的汇报；失败的那次不算（消息没发出去）
    #[test]
    fn a_successful_send_to_main_marks_the_run_as_reported_and_a_failed_one_does_not() {
        let mut tracker = RunTracker::default();
        assert!(tracker.push(&begin("call-1", RETURN_CHANNEL)).is_none());
        assert!(tracker.push(&end("call-1", true)).is_none());
        let first = tracker
            .push(&settled(RunOutcome::Completed))
            .expect("RunSettled 交出这一轮的事实");
        assert_eq!(
            first,
            SettledRun {
                outcome: RunOutcome::Completed,
                reason: None,
                reported: false,
            }
        );

        tracker.push(&begin("call-2", RETURN_CHANNEL));
        tracker.push(&end("call-2", false));
        let second = tracker
            .push(&settled(RunOutcome::Completed))
            .expect("RunSettled 交出这一轮的事实");
        assert!(second.reported, "成功的 send_to_main 算汇报");
    }

    /// 失败原因随 RunSettled 带出；累积在每次 RunSettled 后清空，不串到下一轮
    #[test]
    fn the_error_reason_rides_with_the_settled_run_and_the_tracker_resets() {
        let mut tracker = RunTracker::default();
        tracker.push(&begin("call-1", RETURN_CHANNEL));
        tracker.push(&end("call-1", false));
        tracker.push(&AgentUpdate::Error {
            message: "provider 400".into(),
        });
        let failed = tracker
            .push(&settled(RunOutcome::Failed))
            .expect("RunSettled 交出这一轮的事实");
        assert_eq!(
            failed,
            SettledRun {
                outcome: RunOutcome::Failed,
                reason: Some("provider 400".into()),
                reported: true,
            }
        );

        let next = tracker
            .push(&settled(RunOutcome::Completed))
            .expect("RunSettled 交出这一轮的事实");
        assert_eq!(
            next,
            SettledRun {
                outcome: RunOutcome::Completed,
                reason: None,
                reported: false,
            },
            "上一轮的汇报与原因不串到下一轮"
        );
    }
}
