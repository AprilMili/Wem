//! 成员一轮结束的收尾：订阅成员自己的事件流，RunSettled 到了就回待机、落库、通知主 agent。
//!
//! 收尾按 outcome 分工，一轮只收一次：取消的那一轮归取消方（打断、释放、销毁各自落
//! 状态），完成与失败归这里。队列续跑（一轮异常退出后 core 接着起的那一轮）同样发
//! RunSettled，所以也被盖住。内核不回调业务——它只发事件。

use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use wem_agent_core::agent::background::BackgroundStatus;
use wem_agent_core::agent::events::AgentUpdate;
use wem_agent_core::agent::events::event_stream::{AgentEventStream, SequencedUpdate};

use super::*;
use crate::agent::runtime::SubAgentState;
use crate::agent::runtime::{AgentRunState, ContextHandle, RunOutcome};

// ─── 一轮的事实 ────────────────────────────────────────────────────

/// 一轮结束时的全部事实：结局、失败原因（Error 事件给的）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SettledRun {
    pub outcome: RunOutcome,
    pub reason: Option<String>,
}

/// 观察任务从成员事件流读到的一条：正常更新，或一次落后（丢了多少条）
enum Received {
    Event(SequencedUpdate),
    Lagged(u64),
}

/// 把成员事件流上的更新累积成「这一轮」的事实。纯数据，单测不必起 runtime。
#[derive(Default)]
pub(super) struct RunTracker {
    reason: Option<String>,
}

impl RunTracker {
    /// 喂一条更新；一轮落定时交出这一轮的事实并清空累积
    pub(super) fn push(&mut self, update: &AgentUpdate) -> Option<SettledRun> {
        use AgentUpdate::*;
        match update {
            Error { message } => self.reason = Some(message.clone()),
            RunSettled { outcome } => {
                return Some(SettledRun {
                    outcome: *outcome,
                    reason: self.reason.take(),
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
        .find(|message| message.role() == wem_agent_core::model::vocabulary::Role::Assistant)
        .and_then(|message| message.text_content().map(str::to_string))
        .map(|text| crate::text::truncate_chars(text.trim(), 400))
        .unwrap_or_else(|| "(无文本输出)".into())
}

// ─── 观察任务与收尾 ────────────────────────────────────────────────

impl Session {
    /// 任务真正落成终态时（登记表 CAS 生效那一下）的入口。只有取消不产生完成通知，
    /// 叫不醒成员；其余终态自带完成通知，会把成员叫醒，待机通知归下一轮收尾报
    pub(crate) fn watch_task_terminals(self: &Arc<Self>) {
        let session = Arc::downgrade(self);
        let handle = tokio::runtime::Handle::current();
        self.tasks
            .set_on_terminal(Arc::new(move |agent_id, status| {
                if agent_id == MAIN_AGENT_ID || !matches!(status, BackgroundStatus::Cancelled) {
                    return;
                }
                let Some(session) = session.upgrade() else {
                    return;
                };
                let agent_id = agent_id.to_string();
                handle.spawn(async move {
                    session.report_standby_after_task_terminal(&agent_id).await;
                });
            }));
    }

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
                let settled = loop {
                    let received = tokio::select! {
                        _ = cancel.cancelled() => return,
                        _ = session_cancel.cancelled() => return,
                        received = events.recv() => match received {
                            Ok(event) => Received::Event(event),
                            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                                Received::Lagged(skipped)
                            }
                            Err(broadcast::error::RecvError::Closed) => return,
                        },
                    };
                    let event = match received {
                        Received::Event(event) => event,
                        Received::Lagged(skipped) => {
                            // 丢掉的事件不重放。先把缓冲里还留着的按序喂完——丢的
                            // 可能只是工具事件，这一轮的收口信号仍在缓冲里；缓冲空了
                            // 还没有，才按运行时现状自愈（否则成员显示与落库陈旧到
                            // 下一轮）
                            tracing::warn!(
                                agent = %agent_id,
                                skipped,
                                "成员事件流落后：丢弃的事件不重放"
                            );
                            let mut buffered = None;
                            while let Ok(event) = events.try_recv() {
                                if let Some(settled) = tracker.push(&event.update) {
                                    buffered = Some(settled);
                                }
                            }
                            if let Some(settled) = buffered {
                                break settled;
                            }
                            if let Some(session) = session.upgrade() {
                                session.settle_member_after_lag(&agent_id).await;
                            }
                            continue;
                        }
                    };
                    if let Some(settled) = tracker.push(&event.update) {
                        break settled;
                    }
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
                        reason = %crate::agent::runtime::runtime_error::panic_message(&payload),
                        "成员收尾 panic：已隔离，观察任务继续"
                    );
                }
            }
        });
    }

    /// 一轮结束（完成 / 失败）的收尾：回待机、落库、通知主 agent。
    /// 没续跑才通知：失败 → Failed，否则 → Standby；通知只报状态，摘要写库留给 agent_list。
    /// 等后台任务的待机不是结束：名下还有任务在跑时不报 Standby——任务完成会叫醒它
    /// 接着跑，真正的待机通知归那一轮的收尾；这里若也报，每次任务唤醒 → 收尾都再报一条。
    /// 失败不受此限：那是真终态。押在「任务完成会叫醒它」上的那条通知，任务被取消
    /// （不叫醒成员）时由任务终态回调补，判据就是这里的 pending_standby 欠账。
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
            entry.runtime.clone()
        };
        // 休眠扫描赶在这条 RunSettled 的收尾之前把 runtime 摘了（它只摘不忙的）：
        // 成员已按休眠归位、库里也是，这一轮的状态通知还欠着——主 agent 若在等
        // 「已回待机」，没有这一条它就等下去。读不到摘要，通知只报状态
        let Some(runtime) = runtime else {
            let mut entry = entry.lock().await;
            if entry.transition.is_some() {
                return;
            }
            let failed = matches!(settled.outcome, RunOutcome::Failed);
            let running = !self.tasks.list_active_for_agent(agent_id).is_empty();
            let send = if failed {
                Some(SubAgentState::Failed)
            } else if running {
                None
            } else {
                Some(SubAgentState::Standby)
            };
            match send {
                Some(state) => {
                    entry.pending_standby = false;
                    drop(entry);
                    self.notify_sub_agent_state(agent_id, state).await;
                }
                None => entry.pending_standby = true,
            }
            return;
        };
        // 读消息账有 await，放在锁外；之后重新取锁
        let context = runtime.lock().await.context_handle();
        let summary = last_assistant_text(&context).await;
        let failed = matches!(settled.outcome, RunOutcome::Failed);
        // 失败路径先发 Error 再发 RunSettled（loop_runner 的 settle_failed），原因通常都在；
        // 没有时如实写下，不编一个
        let reason = settled
            .reason
            .unwrap_or_else(|| "（失败前没有留下原因）".to_string());
        let outcome_summary = if failed {
            crate::text::truncate_chars(&format!("失败：{reason}\n{summary}"), 1_000)
        } else {
            summary
        };

        let mut entry = entry.lock().await;
        // 释放进行中：成员要走了，它的行由释放写成 released。这里若再写 idle，落库
        // 顺序一颠倒，一个已释放的成员重启后会被当成休眠成员恢复。取消进行中不跳过：
        // 那一轮若自己跑完，仍归这里收尾
        if entry.transition == Some(AgentTransition::Release) {
            return;
        }
        entry.last_active = std::time::Instant::now();
        // 续跑已经起了（队列里还有输入时 core 接着起的那一轮）：这一轮的状态、落库与通知
        // 全归续跑那一轮的观察收尾——成功或失败都一样，上一轮不单独报也不写
        let continued = {
            let mut rt = runtime.lock().await;
            let continued = rt.is_busy();
            // 执行收尾停在 Settled / Error，子 agent 的常态是待机：覆盖回 Idle
            if !continued {
                rt.set_state(AgentRunState::Idle);
            }
            continued
        };
        // 落库只留 entry 锁：投递起轮要先拿同一把 entry 锁，中间插不进一轮，
        // 「idle 覆盖 running」不会发生；运行时锁不跨持久层 IO——roster / 投递 /
        // 休眠扫描都排它，为一次 SQLite 写把她们全堵住不值
        if !continued {
            // 展示摘要与落库是同一份：agent_list 读内存里的这条，重新装载读库里的
            entry.summary = outcome_summary;
            if let Some(db) = self.deps.db.as_ref() {
                crate::repo::agent_repo::update_summary_and_status(
                    db,
                    agent_id,
                    AgentRunState::Idle.as_str(),
                    &entry.summary,
                );
            }
        }
        // 判定和欠账在同一把 entry 锁里落定：任务终态回调也拿这把锁，谁先看到
        // 「没有别的活动任务且已归位」谁发那一条，不会两边各发一次
        let send_state = if continued {
            None
        } else if failed {
            Some(SubAgentState::Failed)
        } else if self.tasks.list_active_for_agent(agent_id).is_empty() {
            Some(SubAgentState::Standby)
        } else {
            None
        };
        match send_state {
            Some(_) => entry.pending_standby = false,
            None => entry.pending_standby = true,
        }
        drop(entry);
        if !continued {
            self.signal_metadata();
            if let Some(state) = send_state {
                self.notify_sub_agent_state(agent_id, state).await;
            }
        }
    }

    /// 取消落定（不叫醒成员）时按欠账补发。和 settle_member_run 同一把 entry 锁：
    /// 只有上一轮收尾确实压下了一条、且成员已归位 Idle、名下没有别的活动任务，
    /// 才补发并清账；任何一步不成立都留着给下一轮收尾或下一个终态判
    async fn report_standby_after_task_terminal(&self, agent_id: &str) {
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
        let mut entry = entry.lock().await;
        if entry.transition.is_some() || !entry.pending_standby {
            return;
        }
        let Some(runtime) = entry.runtime.clone() else {
            return;
        };
        // 只有收尾已经把状态置回 Idle 才是待机；Settled / Error 是一轮刚结束、
        // 观察任务还没判的窗口，归那一轮收尾，不在这里抢报
        if runtime.lock().await.state() != AgentRunState::Idle {
            return;
        }
        if !self.tasks.list_active_for_agent(agent_id).is_empty() {
            return;
        }
        entry.pending_standby = false;
        drop(entry);
        self.notify_sub_agent_state(agent_id, SubAgentState::Standby)
            .await;
    }

    /// 收口信号丢了之后的一次自愈：事件流落后（Lagged）把这一轮的 RunSettled 挤掉了，
    /// 成员却已经跑完——不补这一下，它会停在上一轮的显示与落库上直到下一轮。
    /// 按运行时现状归位待机；不补发通知：结局（完成还是失败）随事件丢了，发不出
    /// 准确的状态。它仍可以用 agent_list 看到成员已回待机
    pub(super) async fn settle_member_after_lag(self: &Arc<Self>, agent_id: &str) {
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
        let runtime = entry.lock().await.runtime.clone();
        let Some(runtime) = runtime else {
            return;
        };
        // 读消息账有 await，放在锁外；之后重新取锁
        let context = runtime.lock().await.context_handle();
        let summary = last_assistant_text(&context).await;
        let mut entry = entry.lock().await;
        // 取消 / 释放进行中：状态归那条路写，这里不抢
        if entry.transition.is_some() {
            return;
        }
        // 休眠扫描可能已经把 runtime 摘掉：只处理还是这一份的
        if !entry
            .runtime
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &runtime))
        {
            return;
        }
        let idle = {
            let mut rt = runtime.lock().await;
            let idle = !rt.is_busy();
            if idle {
                rt.set_state(AgentRunState::Idle);
            }
            idle
        };
        if idle {
            entry.last_active = std::time::Instant::now();
            entry.summary = summary;
            // 自愈不发通知；名下有任务时记下欠账，任务被取消时由终态回调补
            entry.pending_standby = !self.tasks.list_active_for_agent(agent_id).is_empty();
            // 落库只留 entry 锁（同 settle_member_run）：投递起轮要拿这把锁
            if let Some(db) = self.deps.db.as_ref() {
                crate::repo::agent_repo::update_summary_and_status(
                    db,
                    agent_id,
                    AgentRunState::Idle.as_str(),
                    &entry.summary,
                );
            }
        }
        drop(entry);
        if idle {
            self.signal_metadata();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settled(outcome: RunOutcome) -> AgentUpdate {
        AgentUpdate::RunSettled { outcome }
    }

    /// 失败原因随 RunSettled 带出；累积在每次 RunSettled 后清空，不串到下一轮
    #[test]
    fn the_error_reason_rides_with_the_settled_run_and_the_tracker_resets() {
        let mut tracker = RunTracker::default();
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
            },
            "上一轮的原因不串到下一轮"
        );
    }

    /// 收口信号丢了：成员停在 Settled、库里还是 running，自愈把它归回待机并落库
    #[tokio::test]
    async fn a_member_whose_settlement_signal_was_lost_returns_to_standby() {
        use crate::agent::catalog::snapshot::CatalogSnapshot;
        use crate::agent::config::AgentRecord;
        use crate::agent::sessions::registry::SessionRegistry;
        use crate::agent::sessions::settings::SessionSettings;

        let db = crate::repo::init_memory_db();
        let data_root = tempfile::tempdir().expect("系统临时目录不可用");
        let mgr = SessionRegistry::with_db(
            db.clone(),
            CatalogSnapshot::default(),
            SessionSettings::default(),
            crate::agent::tools::ToolRegistry::new(),
            data_root.path(),
            &data_root.path().join("assistant"),
        );
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        let session = mgr.get_session(&id).unwrap();
        // 借主 agent 的运行时当一名成员：自愈只看运行时的忙闲与终态
        let runtime = session.runtime();
        session.sub_agents.insert(
            "sub-x".into(),
            Arc::new(Mutex::new(AgentEntry {
                runtime: Some(runtime.clone()),
                name: "worker".into(),
                summary: "调研".into(),
                event_tx: session.new_member_stream("sub-x"),
                last_active: std::time::Instant::now(),
                observer_cancel: None,
                transition: None,
                pending_standby: false,
            })),
        );
        crate::repo::agent_repo::start_sub_agent(
            &db,
            crate::repo::agent_repo::SubAgentStart {
                id: "sub-x",
                origin_session: &id,
                name: "worker",
                summary: "调研",
                record: &AgentRecord::default(),
                initial_messages: &[],
                started_at: "2026-01-01T00:00:00Z",
            },
        )
        .expect("登记成员行");
        runtime.lock().await.set_state(AgentRunState::Settled);

        session.settle_member_after_lag("sub-x").await;

        assert_eq!(
            runtime.lock().await.state(),
            AgentRunState::Idle,
            "成员归位待机"
        );
        let row = crate::repo::agent_repo::list_by_session(&db, &id)
            .unwrap()
            .into_iter()
            .find(|row| row.id == "sub-x")
            .expect("成员行在");
        assert_eq!(row.status, "idle", "落库跟上");
    }

    /// 收尾赶在休眠扫描之后：runtime 已被摘掉、成员按休眠归位，但这一轮跑完了，
    /// 「已回待机」仍要发给主 agent——否则等它的主 agent 永远等不到
    #[tokio::test]
    async fn a_member_hibernated_before_its_settlement_still_reports_standby() {
        use crate::agent::catalog::snapshot::CatalogSnapshot;
        use crate::agent::config::AgentRecord;
        use crate::agent::sessions::registry::SessionRegistry;
        use crate::agent::sessions::settings::SessionSettings;

        let db = crate::repo::init_memory_db();
        let data_root = tempfile::tempdir().expect("系统临时目录不可用");
        let mgr = SessionRegistry::with_db(
            db.clone(),
            CatalogSnapshot::default(),
            SessionSettings::default(),
            crate::agent::tools::ToolRegistry::new(),
            data_root.path(),
            &data_root.path().join("assistant"),
        );
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        let session = mgr.get_session(&id).unwrap();
        let mut main_events = mgr
            .get_event_sender(&id)
            .expect("主 agent 事件流")
            .subscribe();
        // 休眠成员的形状：runtime 已销毁
        session.sub_agents.insert(
            "sub-x".into(),
            Arc::new(Mutex::new(AgentEntry {
                runtime: None,
                name: "worker".into(),
                summary: "调研".into(),
                event_tx: session.new_member_stream("sub-x"),
                last_active: std::time::Instant::now(),
                observer_cancel: None,
                transition: None,
                pending_standby: false,
            })),
        );

        session
            .settle_member_run(
                "sub-x",
                SettledRun {
                    outcome: RunOutcome::Completed,
                    reason: None,
                },
            )
            .await;

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let Ok(event) = tokio::time::timeout_at(deadline, main_events.recv()).await else {
                panic!("休眠归位的成员跑完一轮，主 agent 应收到「已回待机」");
            };
            let event = event.expect("事件通道开");
            if let AgentUpdate::InputQueued { text, origin, .. } = event.update
                && origin.kind == "sub_agent"
                && text.contains("已回待机")
            {
                break;
            }
        }
    }

    /// 欠一条待机通知的账按 entry 锁记：第一个任务取消时还有别的在跑，不补；
    /// 最后一个取消才补这一次并清账，再调入口不会重发
    #[tokio::test]
    async fn cancelled_tasks_pay_the_owed_standby_once_until_the_last_is_gone() {
        use crate::agent::catalog::snapshot::CatalogSnapshot;
        use crate::agent::config::AgentRecord;
        use crate::agent::sessions::registry::SessionRegistry;
        use crate::agent::sessions::settings::SessionSettings;
        use wem_agent_core::agent::background::{BackgroundKind, BackgroundSpawn};

        let db = crate::repo::init_memory_db();
        let data_root = tempfile::tempdir().expect("系统临时目录不可用");
        let mgr = SessionRegistry::with_db(
            db.clone(),
            CatalogSnapshot::default(),
            SessionSettings::default(),
            crate::agent::tools::ToolRegistry::new(),
            data_root.path(),
            &data_root.path().join("assistant"),
        );
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        let session = mgr.get_session(&id).unwrap();
        // 直接驱动补发入口：不让登记表回调另起任务干扰时序
        session
            .tasks
            .set_on_terminal(std::sync::Arc::new(|_, _| {}));
        let mut main_events = mgr.get_event_sender(&id).unwrap().subscribe();
        let runtime = session.runtime();
        runtime.lock().await.set_state(AgentRunState::Idle);
        session.sub_agents.insert(
            "sub-x".into(),
            Arc::new(Mutex::new(AgentEntry {
                runtime: Some(runtime),
                name: "worker".into(),
                summary: "调研".into(),
                event_tx: session.new_member_stream("sub-x"),
                last_active: std::time::Instant::now(),
                observer_cancel: None,
                transition: None,
                pending_standby: false,
            })),
        );
        crate::repo::agent_repo::start_sub_agent(
            &db,
            crate::repo::agent_repo::SubAgentStart {
                id: "sub-x",
                origin_session: &id,
                name: "worker",
                summary: "调研",
                record: &AgentRecord::default(),
                initial_messages: &[],
                started_at: "2026-01-01T00:00:00Z",
            },
        )
        .expect("登记成员行");
        let entry = session.sub_agents.get("sub-x").unwrap().value().clone();

        let spawn_task = |summary: &str| {
            session.tasks.clone().spawn(BackgroundSpawn {
                agent_id: "sub-x".into(),
                kind: BackgroundKind::background_command(),
                summary: summary.into(),
                output: None,
                stop: None,
                deadline: None,
            })
        };
        let first = spawn_task("一");
        let second = spawn_task("二");

        // 一轮收尾时名下还有两个任务：压下待机通知，记欠账
        session
            .settle_member_run(
                "sub-x",
                SettledRun {
                    outcome: RunOutcome::Completed,
                    reason: None,
                },
            )
            .await;
        assert!(entry.lock().await.pending_standby, "收尾压下的通知记成欠账");

        // 取消第一个：第二个还在跑，不能补
        assert!(first.settle(BackgroundStatus::Cancelled));
        session.report_standby_after_task_terminal("sub-x").await;
        assert!(entry.lock().await.pending_standby, "还有任务在跑，欠账留着");

        // 取消最后一个：补一次并清账
        assert!(second.settle(BackgroundStatus::Cancelled));
        session.report_standby_after_task_terminal("sub-x").await;
        assert!(!entry.lock().await.pending_standby, "补发后清账");
        session.report_standby_after_task_terminal("sub-x").await;

        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut standby_seen = false;
        loop {
            let Ok(Ok(event)) = tokio::time::timeout_at(deadline, main_events.recv()).await else {
                break;
            };
            if let AgentUpdate::InputQueued { text, origin, .. } = event.update
                && origin.kind == "sub_agent"
                && text.contains("已回待机")
            {
                standby_seen = true;
                break;
            }
        }
        assert!(standby_seen, "最后一个任务取消后应补发「已回待机」");
    }
}
