//! 会话的收件箱：作业 / 工具 / 定时器的生产者 → 会话通知循环。
//!
//! 框架（core 的 background）只产出「哪个作业到了哪种状态」的事实；投给谁、
//! 是否唤醒、怎么排进队列是会话的事，在这里决定。完成通知与定时唤醒共用
//! 一条通道：它们之间有先后可观察，分两条通道顺序就乱了

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use wem_agent_core::agent::background::{BackgroundNotice, BackgroundNotify, BackgroundTask};
use wem_agent_core::agent::message::AgentMessage;

use crate::agent::tools::capabilities::WakeupSink;

use super::MAIN_AGENT_ID;
use super::inbound_source::InboundSource;

/// Session 内通知（tasks/tools/timer 的生产者 → Session 通知循环）。
///
/// text 只放正文——模型侧的来源前缀（[task …] / [timer] / [sub agent …]）
/// 由来源自己拼（InboundSource::label），生产者不各自拼写；
/// source 决定队列优先级与默认的唤醒行为；静默保底提醒显式覆盖唤醒位。
pub struct Notice {
    /// 通知目标 agent；None 表示主 agent
    pub target_agent_id: Option<String>,
    pub text: String,
    /// 来源：决定模型侧前缀、队列优先级与界面渲染（是否进对话流）
    pub source: InboundSource,
    /// 空闲时是否启动一轮。通常与 source 一致；静默保底提醒例外——
    /// 它仍是任务进度来源，但必须主动唤醒 agent 才能起到兜底作用。
    wakes: bool,
}

impl Notice {
    pub fn user(text: String) -> Self {
        Self {
            target_agent_id: None,
            text,
            source: InboundSource::User,
            wakes: true,
        }
    }

    /// 作业完成 / 失败 / 取消 / 超时：回给发起该作业的 agent（主 agent 记 None）
    pub fn task(owner: &str, task_id: &str, text: String) -> Self {
        Self {
            target_agent_id: (owner != MAIN_AGENT_ID).then(|| owner.to_string()),
            text,
            source: InboundSource::Task {
                id: task_id.to_string(),
            },
            wakes: true,
        }
    }

    pub fn sub_agent_report(agent_id: &str, name: String, text: String) -> Self {
        Self {
            target_agent_id: Some(MAIN_AGENT_ID.to_string()),
            text,
            source: InboundSource::SubAgent {
                id: agent_id.to_string(),
                name,
            },
            wakes: true,
        }
    }

    /// 子 agent 的一次状态变化：正文与叫醒规则都在 SubAgentState 里，这里只路由
    pub fn sub_agent_state(agent_id: &str, name: String, state: SubAgentState) -> Self {
        Self {
            target_agent_id: Some(MAIN_AGENT_ID.to_string()),
            text: state.text(),
            source: InboundSource::SubAgent {
                id: agent_id.to_string(),
                name,
            },
            wakes: state.wakes(),
        }
    }

    /// 作业周期进度：同样回给发起该作业的 agent（主 agent 记 None）。
    /// 与完成通知的区别只在 source——它不唤醒空闲 agent（见 Notice::wakes），
    /// 所以内容会留在队列里，等下一次本来就要动起来时在边界被看到
    pub fn task_progress(owner: &str, task_id: &str, elapsed: &str, tail: &str) -> Self {
        Self {
            target_agent_id: (owner != MAIN_AGENT_ID).then(|| owner.to_string()),
            text: format!("已运行 {elapsed}：{tail}"),
            source: InboundSource::TaskProgress {
                id: task_id.to_string(),
            },
            wakes: false,
        }
    }

    /// 作业长时间没有进度到达：仍按进度消息记录，但主动唤醒 agent。
    /// 周期进度若也唤醒，会把任务通知变成自激循环；静默保底提醒每次只隔
    /// 30 分钟，目的正是让模型发现“任务还活着但可能卡住了”。
    pub fn task_attention(owner: &str, task_id: &str, elapsed: &str, tail: &str) -> Self {
        Self {
            target_agent_id: (owner != MAIN_AGENT_ID).then(|| owner.to_string()),
            text: format!(
                "已运行 {elapsed}，仍无通知送达。最后几行输出：{tail}\n\
                 （任务还在跑，看一眼要不要停）"
            ),
            source: InboundSource::TaskProgress {
                id: task_id.to_string(),
            },
            wakes: true,
        }
    }

    /// 作业超过时限被框架停下：回给发起者并唤醒。停法是执行器给的，这里只说结果
    pub fn task_timed_out(owner: &str, task_id: &str, summary: &str) -> Self {
        Self::task(
            owner,
            task_id,
            format!("Background task timed out: {summary}\n\n（超过时限，已按执行器的停法停下）"),
        )
    }

    pub fn timer(target_agent_id: Option<String>, text: String) -> Self {
        Self {
            target_agent_id,
            text,
            source: InboundSource::Timer,
            wakes: true,
        }
    }

    /// 系统提示（错误 / 环境变化 / 收尾闸门）
    pub fn system(target_agent_id: Option<String>, text: String) -> Self {
        Self {
            target_agent_id,
            text,
            source: InboundSource::System,
            wakes: true,
        }
    }

    pub fn wakes(&self) -> bool {
        self.wakes
    }

    /// 通知 → 注入消息：来源标签打头（label 为空则原文），消息身份（种类 + 发送者）
    /// 由来源定。主 agent（inject_and_start）与子 agent（deliver_to_sub_agent）两条
    /// 投递路径共用——标签拼写与消息形态只此一份
    pub fn to_message(&self) -> AgentMessage {
        let label = self.source.label();
        let text = if label.is_empty() {
            self.text.clone()
        } else {
            format!("{label} {}", self.text)
        };
        self.source.message(text)
    }
}

/// 子 agent 的一次状态变化（发给主 agent）。措辞与叫醒规则只在这里写一份。
/// 回待机是常态，只记录不叫醒：结果本身经 send_to_main 到达，再叫一次就是两次；
/// 失败没交回结果、被打断、被释放都得叫醒——不叫，主 agent 就一直等一个不会来的回报
#[derive(Debug, Clone)]
pub enum SubAgentState {
    /// 一轮跑完回待机，结果已交回（或本就没有要交的）
    Standby { summary: String },
    /// 一轮失败，结果没有交回
    Failed { reason: String, summary: String },
    /// 当前这一轮被主 agent 打断
    Interrupted,
    /// 被主 agent 释放，不再是本会话的成员
    Released,
}

impl SubAgentState {
    fn text(&self) -> String {
        match self {
            Self::Standby { summary } => format!("这一轮跑完，已回待机：{summary}"),
            Self::Failed { reason, summary } => format!(
                "子 agent run 失败，任务未完成：{reason}\n最后的输出：{summary}\n\
                 它已回待机；需要的话用 send_to_sub_agent 唤醒它继续，或 release_agent 释放。"
            ),
            Self::Interrupted => {
                "当前这一轮已被主 agent 打断（未回报结果）。它已回待机、上下文保留：\
                 要它继续就再派活（send_to_sub_agent），不要了就 release_agent 释放。"
                    .to_string()
            }
            Self::Released => {
                "已被主 agent 释放，不再是本会话的成员：上下文与它名下的后台任务一并收走，\
                 之后不能再给它派活。"
                    .to_string()
            }
        }
    }

    fn wakes(&self) -> bool {
        match self {
            Self::Standby { .. } => false,
            Self::Failed { .. } | Self::Interrupted | Self::Released => true,
        }
    }
}

/// 会话的收件箱：一条通道、一笔「未送达」的账、一串没到点的定时提醒
pub struct NoticeBus {
    owner_session_id: String,
    notify_tx: mpsc::UnboundedSender<Notice>,
    receiver: tokio::sync::Mutex<Option<NoticeReceiver>>,
    /// 已投递、通知循环还没取走的条数。通道自己不暴露队列长度，而卸载门检
    /// 要知道「完成通知排着没人消费」——这笔账由投递端加、接收端减
    undelivered: Arc<AtomicUsize>,
    /// 还没到点的定时提醒（timer 工具设的）。它们不是执行单元——没有输出、不进
    /// 任务清单——但占着「这个会话还有事没发生」：卸载门检要知道它们在
    wakeups: Mutex<TaskTracker>,
}

impl NoticeBus {
    pub fn new(owner_session_id: String) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let undelivered = Arc::new(AtomicUsize::new(0));
        Self {
            owner_session_id,
            notify_tx: tx,
            receiver: tokio::sync::Mutex::new(Some(NoticeReceiver {
                receiver: rx,
                undelivered: undelivered.clone(),
            })),
            undelivered,
            wakeups: Mutex::new(TaskTracker::new()),
        }
    }

    /// 一次性交出通知接收端（所属 Session 的通知循环拿走）
    pub async fn take_receiver(&self) -> Option<NoticeReceiver> {
        self.receiver.lock().await.take()
    }

    /// 发通知（本 Session 的通知循环消费 → 注入/唤醒主 Agent）。
    /// 完成通知必须保序到达；接收端已关闭时登记表仍保留最终状态。
    pub fn notify(&self, notice: Notice) {
        dispatch(
            &self.notify_tx,
            &self.undelivered,
            &self.owner_session_id,
            notice,
        );
    }

    /// 定时投递：after 之后把 notice 送进通知总线；cancel 先到（会话销毁）就不投。
    /// 到点之前它是这个会话的一笔未了之事，见 has_pending_notices
    pub fn notify_after(&self, after: Duration, notice: Notice, cancel: CancellationToken) {
        let tx = self.notify_tx.clone();
        let undelivered = self.undelivered.clone();
        let owner_session_id = self.owner_session_id.clone();
        self.wakeups
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .spawn(async move {
                tokio::select! {
                    _ = cancel.cancelled() => {}
                    _ = tokio::time::sleep(after) => {
                        dispatch(&tx, &undelivered, &owner_session_id, notice);
                    }
                }
            });
    }

    /// 通知总线上还有没送达的东西：投了还没被通知循环取走的，或定时提醒还没到点的。
    /// 都只在内存里——卸载门检据此不放行
    pub fn has_pending_notices(&self) -> bool {
        self.undelivered.load(Ordering::Acquire) > 0
            || !self
                .wakeups
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .is_empty()
    }
}

/// 框架的通知事实 → 收件箱：措辞在这里，主 agent 的作业折成「投主 agent」（None），
/// 四种事实各走各的来源（完成与超时唤醒、进度不唤醒、静默提醒唤醒）
impl BackgroundNotify for NoticeBus {
    fn notify(&self, notice: BackgroundNotice) {
        let notice = match notice {
            BackgroundNotice::Finished {
                owner,
                task_id,
                text,
            } => Notice::task(&owner, &task_id, text),
            BackgroundNotice::Progress {
                owner,
                task_id,
                elapsed,
                tail,
            } => Notice::task_progress(&owner, &task_id, &elapsed, &tail),
            BackgroundNotice::Attention {
                owner,
                task_id,
                elapsed,
                tail,
            } => Notice::task_attention(&owner, &task_id, &elapsed, &tail),
            BackgroundNotice::TimedOut {
                owner,
                task_id,
                summary,
            } => Notice::task_timed_out(&owner, &task_id, &summary),
        };
        NoticeBus::notify(self, notice);
    }
}

/// 工具只报调用方是谁：主 agent 用 None（通知循环按 MAIN_AGENT_ID 路由），
/// 子 agent 投给自己
impl WakeupSink for NoticeBus {
    fn wakeup_after(
        &self,
        agent_id: &str,
        after: Duration,
        text: String,
        cancel: CancellationToken,
    ) {
        let target = (agent_id != MAIN_AGENT_ID).then(|| agent_id.to_string());
        self.notify_after(after, Notice::timer(target, text), cancel);
    }
}

/// 通知总线的接收端（所属 Session 的通知循环拿着它）。
/// 取走与送到是两件事：泵取走后、注入前卸载，通知会随泵一起消失——
/// 卸载门检要的是「还没交到 agent 手上」，所以账在注入之后才销
pub struct NoticeReceiver {
    receiver: mpsc::UnboundedReceiver<Notice>,
    undelivered: Arc<AtomicUsize>,
}

impl NoticeReceiver {
    pub async fn recv(&mut self) -> Option<Notice> {
        self.receiver.recv().await
    }

    pub fn try_recv(&mut self) -> Result<Notice, mpsc::error::TryRecvError> {
        self.receiver.try_recv()
    }

    /// 这一条已经交到某个 agent 的队列（或确定送不到了）：销一笔「未送达」的账
    pub fn settle(&self) {
        self.undelivered.fetch_sub(1, Ordering::AcqRel);
    }
}

/// 一条通知入总线。先记账再投递：投递与「有没有人在路上」之间不留一个
/// 「已投出去、账上还没有」的窗口。接收端没了就销账、留痕，不中断
fn dispatch(
    tx: &mpsc::UnboundedSender<Notice>,
    undelivered: &AtomicUsize,
    owner_session_id: &str,
    notice: Notice,
) {
    tracing::debug!(
        session = %owner_session_id,
        source = ?notice.source,
        text = %notice.text,
        "任务通知入总线"
    );
    undelivered.fetch_add(1, Ordering::AcqRel);
    if let Err(error) = tx.send(notice) {
        undelivered.fetch_sub(1, Ordering::AcqRel);
        // 接收端没了 = 这个会话此后收不到任何任务完成通知。静默丢弃会让
        // 模型只能靠轮询发现结果，必须留痕——而且要能看出是哪条任务的
        // 通知（来源标签里带 task id）、为什么丢
        tracing::warn!(
            session = %owner_session_id,
            source = ?error.0.source,
            reason = "通知接收端已关闭（会话通知循环已退出）",
            "任务通知未送达，已被丢弃"
        );
    }
}

/// 退休中断说明：把即将被中断的作业列成一条消息。措辞经 prompt，
/// 列举与消息形态在这里；返回 None = 没有在跑的作业，不需要交代。
pub fn interruption_notice(
    running: &[Arc<BackgroundTask>],
    prompt: &dyn crate::agent::prompt::AssemblyPrompt,
) -> Option<AgentMessage> {
    let lines: Vec<crate::agent::prompt::TaskLine<'_>> = running
        .iter()
        // 每条都带 id：重跑与 task_output 靠它认任务，光有摘要认不出来
        .map(|task| crate::agent::prompt::TaskLine {
            summary: &task.summary,
            id: &task.id,
        })
        .collect();
    prompt.task_interruption(&lines).map(|text| {
        AgentMessage::notice(
            wem_agent_core::agent::message::MessageSender::new("system"),
            text,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wem_agent_core::agent::background::{
        BackgroundKind, BackgroundRegistry, BackgroundSpawn, BackgroundStatus,
    };

    fn test_bus() -> (Arc<BackgroundRegistry>, Arc<NoticeBus>) {
        let bus = Arc::new(NoticeBus::new(String::new()));
        let registry = Arc::new(BackgroundRegistry::new(Arc::new(|| {}), bus.clone()));
        (registry, bus)
    }

    fn spawn_spec(owner: &str, summary: &str) -> BackgroundSpawn {
        BackgroundSpawn {
            agent_id: owner.into(),
            kind: BackgroundKind::background_command(),
            summary: summary.into(),
            output: None,
            stop: None,
            deadline: None,
        }
    }

    /// 完成通知回给作业的发起者：子 agent 起的后台作业必须通知子 agent。
    /// 固定投主 agent 时，结束等待的子 agent 永远不会被唤醒（它的结果丢失）
    #[tokio::test]
    async fn finish_notifies_the_owner_agent() {
        let (registry, bus) = test_bus();
        let mut rx = bus.take_receiver().await.unwrap();

        let sub_guard = registry.clone().spawn(spawn_spec("sub-1", "cargo test"));
        sub_guard.finish(BackgroundStatus::Done { exit: Some(0) }, "done".into());
        let notice = rx.recv().await.expect("子 agent 应收到通知");
        assert_eq!(
            notice.target_agent_id.as_deref(),
            Some("sub-1"),
            "通知应回给发起它的子 agent"
        );

        let main_guard = registry.clone().spawn(spawn_spec("main", "cargo build"));
        main_guard.finish(BackgroundStatus::Done { exit: Some(0) }, "done".into());
        let notice = rx.recv().await.expect("主 agent 应收到通知");
        assert_eq!(notice.target_agent_id, None, "主 agent 的作业用 None 路由");
    }

    /// 框架的三种事实各走各的来源：进度不唤醒、静默提醒唤醒、完成唤醒
    #[tokio::test]
    async fn notice_kinds_map_to_sources_and_wake_rules() {
        let (_registry, bus) = test_bus();
        let mut rx = bus.take_receiver().await.unwrap();
        BackgroundNotify::notify(
            bus.as_ref(),
            BackgroundNotice::Progress {
                owner: "main".into(),
                task_id: "t".into(),
                elapsed: "12s".into(),
                tail: "一半了".into(),
            },
        );
        BackgroundNotify::notify(
            bus.as_ref(),
            BackgroundNotice::Attention {
                owner: "main".into(),
                task_id: "t".into(),
                elapsed: "30m".into(),
                tail: "还活着".into(),
            },
        );
        let progress = rx.recv().await.unwrap();
        assert!(!progress.wakes(), "周期进度不唤醒空闲 agent");
        assert!(
            progress.text.contains("已运行 12s：一半了"),
            "{}",
            progress.text
        );
        assert!(matches!(
            progress.source,
            InboundSource::TaskProgress { .. }
        ));
        let attention = rx.recv().await.unwrap();
        assert!(attention.wakes(), "静默保底提醒必须唤醒");
        assert!(matches!(
            attention.source,
            InboundSource::TaskProgress { .. }
        ));
    }

    /// 子 agent 的四种状态变化各走各的叫醒规则：回待机只记录，失败 / 打断 / 释放叫醒；
    /// 来源都是 SubAgent（带它的 id 与名字），目标都是主 agent
    #[test]
    fn sub_agent_states_map_to_sources_and_wake_rules() {
        let states = [
            (
                SubAgentState::Standby {
                    summary: "干完了".into(),
                },
                false,
                "已回待机：干完了",
            ),
            (
                SubAgentState::Failed {
                    reason: "provider 400".into(),
                    summary: "干了一半".into(),
                },
                true,
                "run 失败，任务未完成：provider 400",
            ),
            (SubAgentState::Interrupted, true, "已被主 agent 打断"),
            (SubAgentState::Released, true, "已被主 agent 释放"),
        ];
        for (state, wakes, expected) in states {
            let notice = Notice::sub_agent_state("sub-1", "worker".into(), state);
            assert_eq!(
                notice.target_agent_id.as_deref(),
                Some(MAIN_AGENT_ID),
                "状态变化都发给主 agent"
            );
            assert!(
                matches!(
                    &notice.source,
                    InboundSource::SubAgent { id, name } if id == "sub-1" && name == "worker"
                ),
                "来源带成员的 id 与名字：{:?}",
                notice.source
            );
            assert_eq!(notice.wakes(), wakes, "叫醒规则：{expected}");
            assert!(
                notice.text.contains(expected),
                "正文应含「{expected}」：{}",
                notice.text
            );
        }
    }

    /// 退休中断说明：指明是哪个任务、并说明为什么没有结果
    #[test]
    fn interruption_notice_lists_tasks_and_reason() {
        let (registry, _bus) = test_bus();
        let _guard = registry.clone().spawn(spawn_spec("main", "cargo test"));
        let running = registry.running();
        let prompt = crate::agent::prompt::DefaultPrompt;
        let message = interruption_notice(&running, &prompt).expect("有任务就该有说明");
        let text = message.text_content().unwrap_or_default();
        assert_eq!(
            message.kind(),
            &wem_agent_core::agent::message::MessageKind::Notice
        );
        assert!(text.contains("被中断"), "{text}");
        assert!(text.contains("cargo test"), "说明要指明是哪个任务: {text}");
        assert!(
            text.contains(&format!("- cargo test（{}）", running[0].id)),
            "每条带 id，重跑与 task_output 靠它认任务: {text}"
        );
        assert!(
            interruption_notice(&[], &prompt).is_none(),
            "没有任务时不需要交代"
        );
    }

    /// 定时提醒到点之前是这个会话的未了之事：总线上看得到它；到点投递，
    /// 会话销毁（cancel）则不投。卸载门检靠它才知道「还有提醒没到点」
    #[tokio::test]
    async fn scheduled_wakeup_is_pending_until_it_fires_or_is_cancelled() {
        let bus = NoticeBus::new(String::new());
        let mut rx = bus.take_receiver().await.unwrap();
        assert!(!bus.has_pending_notices(), "空总线没有未送达的东西");

        bus.notify_after(
            Duration::from_millis(20),
            Notice::timer(None, "回来看构建".into()),
            CancellationToken::new(),
        );
        assert!(bus.has_pending_notices(), "没到点的提醒算未送达");

        let fired = tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .expect("到点应投递")
            .expect("通道开");
        assert_eq!(fired.text, "回来看构建");
        rx.settle();
        tokio::time::timeout(Duration::from_secs(2), async {
            while bus.has_pending_notices() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("投递完任务退出，总线回到空闲");

        let cancel = CancellationToken::new();
        bus.notify_after(
            Duration::from_secs(3600),
            Notice::timer(None, "不会到点".into()),
            cancel.clone(),
        );
        cancel.cancel();
        tokio::time::timeout(Duration::from_secs(2), async {
            while bus.has_pending_notices() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("会话销毁：提醒随之撤销");
        assert!(rx.try_recv().is_err(), "被撤销的提醒不投递");
    }

    /// 未送达的账销在「交给 agent」之后，不是「泵取走」之后：取走与注入之间
    /// 卸载，通知会随泵一起消失——门检必须看得到它还在路上
    #[tokio::test]
    async fn a_notice_stays_pending_until_the_pump_hands_it_to_an_agent() {
        let bus = NoticeBus::new(String::new());
        let mut rx = bus.take_receiver().await.unwrap();
        bus.notify(Notice::system(None, "构建完成".into()));
        assert!(bus.has_pending_notices(), "投出去就算未送达");

        let notice = rx.recv().await.expect("通道开");
        assert_eq!(notice.text, "构建完成");
        assert!(
            bus.has_pending_notices(),
            "泵取走不等于送到：注入之前仍算未送达"
        );

        rx.settle();
        assert!(!bus.has_pending_notices(), "注入完成才销账");
    }
}
