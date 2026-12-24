//! Agent 事件怎么落成界面状态：拉取广播、分派、收尾与连接守护。
//!
//! 用户动作怎么变成后台命令见 requests.rs。

use std::time::{Duration, Instant};

use tokio::sync::broadcast;

use wem_protocol::wire::agent::event::{AgentEvent, PhaseView};

use wem_protocol::wire::agent::run::{InboundSourceView, RunOutcome};
use wem_protocol::wire::agent::session::SessionRosterView;

use crate::app::root::agent_comm::{PendingQuestion, QueuedInput};
use crate::app::{App, AppPhase, ChatEntry, RetryWait};

/// 取消硬超时：Cancelling 超过此时长仍未收到 RunSettled / Error 就强制回空闲。
/// 服务端保证 2 秒内落定，这条只是兜底——abort RPC 丢了也不能让界面永远停在
/// 「stopping」
const CANCEL_FORCE_IDLE: Duration = Duration::from_secs(8);
/// 断联放弃阈值：覆盖 WS 客户端的 1-10s 重连退避。
/// 超过说明连接长时间未恢复：放弃本 loop（否则 UI 永久停在等待态）
const DISCONNECT_GIVEUP: Duration = Duration::from_secs(15);

/// 排空 broadcast 接收端：Closed 置 None。返回 (事件, 是否发生过滞后)。
/// 三条事件流（主对话 / roster / 子 agent）共用同一份判定。
/// 滞后意味着事件被丢弃。
/// 调用方必须据此重取原子快照。
/// 丢一个 RunSettled，UI 就永远卡在忙碌态（多 agent 时事件量翻倍，滞后概率随之上升）
fn drain_rx<T: Clone>(rx: &mut Option<broadcast::Receiver<T>>) -> (Vec<T>, bool) {
    let Some(r) = rx.as_mut() else {
        return (Vec::new(), false);
    };
    let mut out = Vec::new();
    let mut lagged = false;
    loop {
        match r.try_recv() {
            Ok(v) => out.push(v),
            Err(broadcast::error::TryRecvError::Empty) => break,
            Err(broadcast::error::TryRecvError::Closed) => {
                *rx = None;
                break;
            }
            Err(broadcast::error::TryRecvError::Lagged(_)) => {
                lagged = true;
                continue;
            }
        }
    }
    (out, lagged)
}
impl App {
    pub(crate) fn poll_agent_events(&mut self) {
        if !self.agent.client.connected() {
            // 断线期间先立住重取标记：重连后的第一帧就拉一次原子快照
            self.agent.resync_needed = true;
        } else if self.agent.resync_needed && !self.agent.session_id.is_empty() {
            self.agent.resync_needed = false;
            self.request_resume_session(self.agent.session_id.clone());
        }
        self.check_cancel_timeout();
        self.check_connection_lost();
        // 主 agent 事件（主对话流）
        let (events, lagged) = drain_rx(&mut self.agent.rx);
        if lagged {
            // 丢事件 = 状态可能已失真（phase/流式缓冲/名册都可能落后）：
            // 拉一次原子快照重建，而不是带着丢失的事件继续跑
            self.agent.resync_needed = true;
        }
        if !events.is_empty() {
            // 事件到达必重绘（空闲态的 SystemNotice 推送也要显示出来——
            // 空闲 tick 不重绘，靠这个标记唤醒绘制）
            self.needs_redraw = true;
            for event in events {
                self.handle_agent_event(event);
            }
        }
        // 子 agent 事件（观察流）
        self.poll_sub_agent_events();
        // roster 推送（执行单元条）
        self.poll_roster_push();
    }

    /// roster 推送：替换本地名册（条的数据源；过滤当前会话）
    fn poll_roster_push(&mut self) {
        let (pushes, lagged): (Vec<(String, SessionRosterView)>, bool) =
            drain_rx(&mut self.agent.roster_rx);
        if lagged {
            // 名册推送本身是全量快照，滞后丢的只是旧版本——但顺带重取一次
            // 快照让观察视图/条一次性对齐，成本极低
            self.agent.resync_needed = true;
        }
        let sid = self.agent.session_id.clone();
        for (session_id, roster) in pushes {
            if session_id == sid {
                // 名册变化 = 有单元被派发 / 收工：静默时钟跟着走
                self.touch_activity();
                // 名册回填子 agent 卡：标题（派发参数不进事件流，建卡时可能只有
                // 短 id，这里换成名字/任务首行）与自检发现（卡片是名册行在对话里
                // 的投影，两者一起跟着名册刷新）
                for e in &roster.sub_agents {
                    let title = roster_title(e);
                    let readiness = e.readiness.clone();
                    self.main.chat.update_sub_agent(&e.id, |card| {
                        let ChatEntry::SubAgentCard {
                            title: t,
                            readiness: r,
                            ..
                        } = card
                        else {
                            return false;
                        };
                        let mut changed = false;
                        if !title.is_empty() && *t != title {
                            *t = title;
                            changed = true;
                        }
                        if *r != readiness {
                            *r = readiness;
                            changed = true;
                        }
                        changed
                    });
                }
                self.units.apply_roster(roster);
                self.needs_redraw = true;
            }
        }
    }

    /// 子 agent 实时事件：追加缓冲 + 主对话插「派发 / 结束」提示条。
    /// 过程文字不进主对话（只在观察视图可见）
    fn poll_sub_agent_events(&mut self) {
        let (sub_events, lagged): (Vec<(String, AgentEvent)>, bool) =
            drain_rx(&mut self.agent.sub_rx);
        if lagged {
            // 子 agent 事件滞后：观察视图可能缺行（工具卡/正文断了）——
            // 拉一次会话快照让观察视图按存档重建
            self.agent.resync_needed = true;
        }
        if sub_events.is_empty() {
            return;
        }
        self.needs_redraw = true;
        // 子 agent 的流式 / 工具事件同样是进展（并行单元的动静也在等它）
        self.touch_activity();
        for (agent_id, event) in sub_events {
            // 还没这个 agent 的卡 → 建一张（卡片自己就是「见过」的记录，
            // 不另存集合：另存一份的下场是落定时清掉、下一个事件又建成新卡，
            // 复活逻辑永远轮不到，同一个 agent 每轮多出一张卡）
            if !self.main.chat.has_sub_agent_card(&agent_id) {
                // 标题优先就地取本地名册（推送可能在这卡建立之前到过——
                // 回填窗口会错过，曾出现卡片一直是短 id 的情况）
                let short = &agent_id[..8.min(agent_id.len())];
                let title = self
                    .units
                    .roster
                    .as_ref()
                    .and_then(|r| r.sub_agents.iter().find(|e| e.id == agent_id))
                    .map(roster_title)
                    .filter(|t| !t.is_empty())
                    .unwrap_or_else(|| format!("子 agent {short}"));
                let readiness = self
                    .units
                    .roster
                    .as_ref()
                    .and_then(|r| r.sub_agents.iter().find(|e| e.id == agent_id))
                    .map(|e| e.readiness.clone())
                    .unwrap_or_default();
                self.main.chat.push_entry(ChatEntry::SubAgentCard {
                    id: agent_id.clone(),
                    title,
                    done: false,
                    failed: false,
                    tool_count: 0,
                    last_action: "初始化…".into(),
                    started: Instant::now(),
                    readiness,
                });
            }
            // 对话内容进子视图（与主对话同一投影）；落定收尾另记。
            // 收口只有一个信号 RunSettled（成功 / 取消 / 失败都发）：把 Error
            // 也算成收口，卡片会先被判失败、再被随后的 RunSettled 判成功
            let settled = matches!(&event, AgentEvent::RunSettled { .. });
            let failed = matches!(
                &event,
                AgentEvent::RunSettled {
                    outcome: RunOutcome::Failed
                }
            );
            // 卡片随事件原地更新：落定转终态；工具事件记计数与最近动作；
            // 其余事件唤醒（待机卡收到新事件即转回运行态）
            if settled {
                self.main.chat.sub_agent_settle(&agent_id, failed);
            } else {
                match &event {
                    AgentEvent::ToolCallBegin { name, .. } => {
                        self.main.chat.sub_agent_tool_begin(&agent_id, name)
                    }
                    AgentEvent::ToolCallEnd { summary, .. } => {
                        self.main.chat.sub_agent_tool_end(&agent_id, summary)
                    }
                    _ => {
                        self.main.chat.sub_agent_revive(&agent_id);
                    }
                }
            }
            // 子 agent 的审批同样要进入可交互模态；回执只带 approval_id，
            // 由 daemon 精确找到这个子 agent 的挂起槽。
            if self.phase != AppPhase::Cancelling
                && let AgentEvent::PermissionRequired {
                    approval_id,
                    tool_name,
                    args,
                    message,
                    reason,
                    suggestions,
                    ..
                } = &event
            {
                self.show_permission_request(
                    approval_id.clone(),
                    tool_name.clone(),
                    args.clone(),
                    message.clone(),
                    reason.clone(),
                    suggestions.clone(),
                );
            }
            let view = self.units.views.entry(agent_id.clone()).or_default();
            view.chat.apply_event(&event);
            // 观察子 agent 时 header 的 ctx% 读这张表：占用是「这个 agent
            // 自己」的事实，主对话的 env 不能顶替（否则看到的永远是主
            // agent 的数字）
            match &event {
                AgentEvent::ContextChanged {
                    used,
                    budget_tokens,
                    ..
                } => {
                    let usage = self.units.usage.entry(agent_id.clone()).or_default();
                    usage.used = *used;
                    usage.budget_tokens = *budget_tokens;
                }
                // token 只在服务商回报了才记
                AgentEvent::UsageReported { report, .. } => {
                    let usage = self.units.usage.entry(agent_id.clone()).or_default();
                    usage.total_input_tokens += report.input_tokens as u64;
                    usage.total_cached_input_tokens += report.cached_input_tokens as u64;
                    usage.last_input_tokens = report.input_tokens;
                    usage.last_cached_input_tokens = report.cached_input_tokens;
                }
                _ => {}
            }
            if settled {
                view.chat.finalize_streaming();
                view.chat.settle_run_details();
                view.chat.push_entry(ChatEntry::SystemInfo {
                    text: "（本轮结束）".into(),
                });
            }
        }
    }

    /// 主对话的一轮收尾，唯一入口：收掉流式残余、折叠过程、计时与重试提示，
    /// 阶段回空闲。正常落定、失败、取消超时、断联放弃、取消中再按一次中断
    /// 都不另写一套——漏一步，取消后还在飞的字就留在缓冲里并进下一轮
    pub(crate) fn finish_run(&mut self, error: Option<String>) {
        self.main.chat.finalize_streaming();
        self.main.chat.settle_run_details();
        if let Some(message) = error {
            self.main
                .chat
                .push_entry(ChatEntry::Error { text: message });
        }
        // 本轮起点（header 阶段行的用时读它）与重试提示都只活到这一轮结束：
        // 漏一条，下一轮的耗时就从上一轮开始算
        self.run_started = None;
        self.retry = None;
        self.phase = AppPhase::Idle;
        self.agent.cancel_started = None;
        // 收尾常发生在没有事件的 tick 上（取消超时 / 断联放弃）：阶段变了画面
        // 就得跟着变，否则「stopping」留在屏幕上直到下一次按键
        self.needs_redraw = true;
    }

    /// 取消兜底：超时直接走正常收尾，停在 Cancelling 的流式残余与工具卡一并落定
    fn check_cancel_timeout(&mut self) {
        if self.phase == AppPhase::Cancelling
            && let Some(started) = self.agent.cancel_started
            && started.elapsed() > CANCEL_FORCE_IDLE
        {
            self.finish_run(None);
        }
    }

    /// loop 进行中断联兜底：事件推送与连接解耦后，重连成功即接上事件流
    /// （RunSettled 能到，UI 自然恢复）；断联超过 DISCONNECT_GIVEUP 说明连接
    /// 长时间未恢复——放弃本 loop，否则 UI 永久停在等待态。
    /// 健康连接下此检查零副作用。
    fn check_connection_lost(&mut self) {
        // 空闲以外的每个阶段都是「本轮还没收尾」：这一份等待断了线只能等回来
        if self.phase == AppPhase::Idle || self.agent.client.connected() {
            self.agent.disconnected_since = None;
            return;
        }
        let started = *self
            .agent
            .disconnected_since
            .get_or_insert_with(Instant::now);
        if started.elapsed() > DISCONNECT_GIVEUP {
            self.agent.disconnected_since = None;
            self.finish_run(Some("连接中断，回复已停止（重连后可继续对话）".into()));
        }
    }

    fn handle_agent_event(&mut self, event: AgentEvent) {
        // 主 agent 的每个事件（流式增量 / 工具事件 / 阶段变化 / 用量）都是
        // 「有进展」：静默时钟的唯一打点在事件入口，tick 不打点
        self.touch_activity();
        // 对话内容一律投影，取消中也不例外。
        // 取消期间到达的收尾文本与工具卡都该看得见。
        // 在投影前按取消态 return 的话，那些事件连卡都建不出来。
        // 随后的 ToolCallEnd 找不到卡只能静默丢弃
        self.main.chat.apply_event(&event);
        // 队列记账与「取消中」无关：InputQueued / InputClaimed 只维护排队区，
        // 既不改阶段也不弹浮层。如果把它们一起挡在取消门外面，打断后排队行
        // 就没人销账，界面上一挂到底（实拍「一打断，那条排队消息永远在那」）——
        // 时序上必然如此：客户端先把状态置成取消中，服务端处理完发回执时
        // 客户端还在取消中
        let queue_bookkeeping = matches!(
            &event,
            AgentEvent::InputQueued { .. } | AgentEvent::InputClaimed { .. }
        );
        // 重试提示只活到这次生成有了结果：成功后的第一个增量、再次失败的下一个
        // Retry、最终失败的 Error。队列记账不是结果——退避等待中你发一条消息，
        // InputQueued 不能让倒计时消失
        if !queue_bookkeeping {
            self.retry = None;
        }
        if !queue_bookkeeping && self.phase == AppPhase::Cancelling {
            // 取消中只认终局事件：其余编排副作用（推进阶段、弹审批/提问
            // 浮层）不做——取消是用户发起的，不该被半路事件改回别的状态。
            // 通配是故意的：协议加新事件时默认落进「不处理」，最坏是慢到
            // CANCEL_FORCE_IDLE（8 秒）才回空闲，不是永久卡在取消中
            match event {
                AgentEvent::RunSettled { .. } => self.finish_run(None),
                AgentEvent::Error { message } => self.finish_run(Some(message)),
                _ => {}
            }
            return;
        }
        // 对话内容投影（文本 / 思考 / 工具调用系）——与子 agent 观察视图
        // 共用同一份（ChatState::apply_event：两处渲染同一结构，投影同源）
        match event {
            // 流式输出不再强制跳底：用户翻看过历史时，新内容从底部增长、
            // 视图保持原位（已在底部则渲染层继续贴底跟随）
            AgentEvent::TextDelta { .. } => self.phase = AppPhase::Streaming,
            AgentEvent::ToolCallBegin { .. } => {
                self.phase = AppPhase::ExecutingTools;
            }
            AgentEvent::ThinkingDelta { .. }
            | AgentEvent::ToolProgress { .. }
            | AgentEvent::ToolCallEnd { .. } => {}
            // 单 loop 结束：UI 无动作；事件为 hook/扩展提供 loop 边界信号
            AgentEvent::LoopEnd => {}
            // 排队可见性：维护排队列表（Alt+↑ 撤回编辑的数据源）。
            // 只有用户输入进队列：机器来源（任务完成 / 定时唤醒 / 子 agent
            // 状态）既不显示也不可撤回，记下来只会让「有排队」的判据把
            // /clear 等操作误拦、把空闲的 Esc 变成空操作；它们的正文由
            // InputClaimed 自带，不依赖本地副本
            AgentEvent::InputQueued {
                id,
                text,
                source,
                delivery,
            } => {
                if matches!(&source, InboundSourceView::User) {
                    self.agent.queued_inputs.push(QueuedInput {
                        id,
                        text,
                        source,
                        delivery,
                    });
                }
            }
            AgentEvent::InputClaimed { id, text, source } => {
                // 被服务端消费（真正开跑）。正文取自事件本身：排队区里没有这一条
                // （没收到 InputQueued / steer 并入了当前轮 / 事件顺序不同）时
                // 消息照样要进对话流——事件自足是这里的规矩。
                // 排队区只剩「撤回编辑」（Alt+↑）的数据源：有条目就顺手移除，
                // 没有也不影响显示
                if let Some(pos) = self.agent.queued_inputs.iter().position(|q| q.id == id) {
                    self.agent.queued_inputs.remove(pos);
                }
                // 与历史重建同一份投影：按服务端落库的同一形态（来源定下的
                // 角色 + 类别标签，标签已在落库文本里）构造消息，显示决策只在
                // project_message 里。机器事件（任务完成 / 定时唤醒 / 进度
                // 报告）在那里投影为 None——进上下文不进对话流
                let message = source.message(text);
                if let Some(entry) = crate::app::project_message(&message) {
                    // 先落定上一轮的助手回复：followUp 被消费时 loop 在继续、
                    // 不发 RunSettled，上一轮回复还留在流式缓冲里；而流式
                    // 缓冲渲染在所有 entries 之后。不先落定，这条消息（entry）
                    // 就会压在上一轮回复上方（用户实拍的问题）。落定后顺序自然正确
                    self.main.chat.finalize_streaming();
                    self.main.chat.push_entry(entry);
                }
            }
            AgentEvent::StepProgress { step, max_steps } => {
                self.main.chat.step = step;
                self.main.chat.max_steps = max_steps;
            }
            AgentEvent::PhaseChanged { phase } => match phase {
                PhaseView::PreparingStep => self.phase = AppPhase::Thinking,
                PhaseView::GeneratingModel => self.phase = AppPhase::Streaming,
                PhaseView::ExecutingTools => self.phase = AppPhase::ExecutingTools,
                // daemon 的监督者收到取消请求：与本地按键置的 Cancelling 同一个阶段。
                // 取消起点也要记——超时兜底只认它，别的客户端发起的取消没有本地按键那一下
                PhaseView::Cancelling => {
                    self.phase = AppPhase::Cancelling;
                    self.agent.cancel_started.get_or_insert_with(Instant::now);
                }
                // 循环起止与终态都不是收工信号：这一轮只有 RunSettled / Error
                // 一个收口。拿阶段广播落定，Cancel 之后迟到的 PhaseChanged 就会
                // 把收工后的界面又写回忙碌态
                PhaseView::Initializing
                | PhaseView::Completed
                | PhaseView::Cancelled
                | PhaseView::Failed => {}
            },
            // 模型调用失败、循环在退避重试：header 阶段行据此说明在等什么。
            // 倒计时从到达这一刻起算，而不是把时长原样挂到下一条事件
            AgentEvent::Retry {
                attempt,
                max_attempts,
                delay_ms,
                reason,
            } => {
                self.retry = Some(RetryWait {
                    attempt,
                    max_attempts,
                    since: Instant::now(),
                    delay: Duration::from_millis(delay_ms),
                    reason,
                });
            }
            // 权限审批必须强制跳底：不跳用户看不到审批提示，
            // 对话会卡在 WaitingPermission 无法继续
            AgentEvent::PermissionRequired {
                approval_id,
                tool_name,
                args,
                message,
                reason,
                suggestions,
                ..
            } => {
                self.show_permission_request(
                    approval_id,
                    tool_name,
                    args,
                    message,
                    reason,
                    suggestions,
                );
            }
            // 上下文变了：小数字（占用的分类、预算、压缩状态）随信号到，直接写 env，
            // 不另查 agent.context——整份报告（分段、历史、警告）才按需查
            AgentEvent::ContextChanged {
                used,
                budget_tokens,
                compact,
                ..
            } => {
                self.env.used = used;
                self.env.budget_tokens = budget_tokens;
                self.env.compact = compact;
            }
            // 服务商回报了才记 token：每步至多一条的事实，统计与 cache 芯片从它取
            AgentEvent::UsageReported { report, .. } => {
                self.env.total_input_tokens += report.input_tokens as u64;
                self.env.total_output_tokens += report.output_tokens as u64;
                self.env.total_cached_input_tokens += report.cached_input_tokens as u64;
                // 单次上报的账（降本看的是这一行：这一轮花了多少、缓存省了多少）
                self.env.record_usage_report(
                    report.input_tokens,
                    report.cached_input_tokens,
                    report.output_tokens,
                );
            }
            AgentEvent::SystemNotice { text } => {
                // 系统提示即时显示。流式缓冲非空时不 finalize——通知插在消息流
                // 中间即可，回复继续在缓冲里流（否则被切成两段）。
                // 排队回执不再走这里：daemon 已停发（InputQueued 事件携带
                // 全部排队信息，排队区据此渲染），不需要猜前缀过滤
                if self.main.chat.streaming_text.is_empty()
                    && self.main.chat.streaming_thinking.is_empty()
                {
                    self.main.chat.finalize_streaming();
                }
                self.main.chat.push_entry(ChatEntry::SystemInfo {
                    text: format!("ℹ {text}"),
                });
            }
            // 提问（ask_user）：进入浮层态逐题选择（↑↓ 移动、Enter 确认、Esc 放弃）。
            // auto_resolution_ms 给出自动解决窗口（到点按下标 0 自动提交）
            AgentEvent::UserQuestionRequired {
                questions,
                auto_resolution_ms,
            } => {
                self.phase = AppPhase::WaitingQuestion;
                self.context_view.close();
                self.agent.pending_question = Some(PendingQuestion::from_snapshot(
                    questions,
                    auto_resolution_ms,
                ));
                self.main.scroll.auto_follow = true;
            }
            AgentEvent::RunSettled { .. } => {
                self.finish_run(None);
            }
            AgentEvent::Error { message } => {
                self.finish_run(Some(message));
            }
        }
    }
}

/// 子 agent 卡标题：派发时起的名字优先；没名字取任务摘要首行——
/// 整个任务文本当标题会把卡撑爆，首行足够辨认
fn roster_title(entry: &wem_protocol::wire::agent::session::RosterEntryView) -> String {
    if !entry.name.is_empty() {
        entry.name.clone()
    } else {
        entry.summary.lines().next().unwrap_or_default().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{queued, test_app};
    use wem_protocol::wire::agent::context::{CompactStatus, ContextUsedView};

    /// 排队条目被服务端消费（InputClaimed）时，才把它转成正式用户消息进对话流
    #[tokio::test]
    async fn claimed_input_becomes_user_message() {
        let mut app = test_app().await;
        app.agent.queued_inputs.push(queued("q1", "排队消息"));
        app.handle_agent_event(AgentEvent::InputClaimed {
            id: "q1".into(),
            text: "排队消息".into(),
            source: InboundSourceView::User,
        });
        assert!(app.agent.queued_inputs.is_empty(), "排队区应移除该条");
        assert!(
            app.main
                .chat
                .entries
                .iter()
                .any(|e| matches!(e, ChatEntry::UserMessage { text } if text == "排队消息")),
            "被消费的排队消息应转成用户消息进对话流"
        );
    }

    /// 实时与历史重建共用同一份投影：同一条子 agent 汇报，InputClaimed
    /// 实时进流与服务端落库形态经 rebuild_entries 读库，投影出的条目必须
    /// 一致——两条路径分开投影时，实时与重启后会长成两个样
    #[tokio::test]
    async fn claimed_and_rebuilt_projection_agree() {
        let mut app = test_app().await;
        let source = InboundSourceView::SubAgent {
            id: "sub-1".into(),
            name: "检索员".into(),
        };
        app.agent.queued_inputs.push(QueuedInput {
            id: "q1".into(),
            // 入队文本带来源标签（服务端构造落库消息时加的），与消息记录一致
            text: "[sub agent 检索员] 找到了三个候选".into(),
            source: source.clone(),
            delivery: wem_protocol::wire::agent::run::DeliveryMode::Steer,
        });
        app.handle_agent_event(AgentEvent::InputClaimed {
            id: "q1".into(),
            text: "[sub agent 检索员] 找到了三个候选".into(),
            source: source.clone(),
        });

        let expected = "🤖 检索员：找到了三个候选";
        assert!(
            matches!(app.main.chat.entries.last(), Some(ChatEntry::SystemInfo { text }) if text == expected),
            "实时路径应投影为带名字的单行"
        );

        // 服务端落库的同一形态（同一份来源 → 消息）交给历史重建
        let persisted = source.message("[sub agent 检索员] 找到了三个候选");
        let rebuilt = crate::app::session::rebuild_entries(&[persisted]);
        assert!(
            matches!(rebuilt.last(), Some(ChatEntry::SystemInfo { text }) if text == expected),
            "重建路径应投影出同样的条目"
        );
    }

    /// 空闲输入同样先收到入队/销账事件。用户消息只能由 InputClaimed 生成；
    /// 本地提交路径不得再乐观插入一份。
    #[tokio::test]
    async fn queued_and_claimed_input_renders_once() {
        let mut app = test_app().await;
        app.handle_agent_event(AgentEvent::InputQueued {
            id: "q1".into(),
            text: "你好".into(),
            source: InboundSourceView::User,
            delivery: wem_protocol::wire::agent::run::DeliveryMode::Steer,
        });
        assert!(
            !app.main
                .chat
                .entries
                .iter()
                .any(|e| matches!(e, ChatEntry::UserMessage { .. })),
            "InputQueued 只进入排队区，不推进对话流"
        );

        app.handle_agent_event(AgentEvent::InputClaimed {
            id: "q1".into(),
            text: "你好".into(),
            source: InboundSourceView::User,
        });
        let count = app
            .main
            .chat
            .entries
            .iter()
            .filter(|e| matches!(e, ChatEntry::UserMessage { text } if text == "你好"))
            .count();
        assert_eq!(count, 1, "同一条输入只能显示一次");
    }

    /// 排队区里没有该 id（没收到入队事件 / 已被取回 / steer 并入当前轮）：
    /// InputClaimed 自带正文，照样要进对话流——否则消息进了上下文，界面上永远
    /// 不出现（子 agent 汇报曾因此整条丢失）
    #[tokio::test]
    async fn claimed_without_queued_entry_still_renders_from_the_event_text() {
        let mut app = test_app().await;
        let source = InboundSourceView::SubAgent {
            id: "sub-1".into(),
            name: "检索员".into(),
        };
        app.handle_agent_event(AgentEvent::InputClaimed {
            id: "gone".into(),
            text: "[sub agent 检索员] 找到了三个候选".into(),
            source,
        });
        assert!(
            app.main
                .chat
                .entries
                .iter()
                .any(|e| matches!(e, ChatEntry::SystemInfo { text } if text == "🤖 检索员：找到了三个候选")),
            "排队区没配上也必须显示：正文来自事件本身"
        );
    }

    /// SystemNotice 直接进对话流——排队回执已由 daemon 停发（InputQueued
    /// 事件携带全部排队信息），这里不再需要猜前缀过滤
    #[tokio::test]
    async fn system_notice_displays_directly() {
        let mut app = test_app().await;
        app.handle_agent_event(AgentEvent::SystemNotice {
            text: "连接已恢复".into(),
        });
        assert!(
            app.main.chat.entries.iter().any(
                |e| matches!(e, ChatEntry::SystemInfo { text } if text.contains("连接已恢复"))
            ),
            "系统提示应直接显示"
        );
    }

    /// 手动压缩的成功经 SystemNotice 到达：对话流出现「上下文已压缩」提示行
    #[tokio::test]
    async fn compaction_success_notice_renders_as_a_system_info_line() {
        let mut app = test_app().await;
        app.handle_agent_event(AgentEvent::SystemNotice {
            text: "上下文已压缩：旧对话收进摘要，窗口已释放".into(),
        });
        assert!(
            app.main.chat.entries.iter().any(|e| matches!(
                e,
                ChatEntry::SystemInfo { text } if text == "ℹ 上下文已压缩：旧对话收进摘要，窗口已释放"
            )),
            "压缩成功提示应显示"
        );
    }

    /// 手动压缩的失败经 Error 到达时没有运行在进行：只多一行错误，
    /// 阶段、取消态与计时起点都不动
    #[tokio::test]
    async fn error_outside_a_run_only_adds_the_error_line() {
        let mut app = test_app().await;
        app.handle_agent_event(AgentEvent::Error {
            message: "压缩未完成：摘要生成失败（上下文与记录未改动）".into(),
        });
        assert!(
            app.main.chat.entries.iter().any(|e| matches!(
                e,
                ChatEntry::Error { text } if text.starts_with("压缩未完成")
            )),
            "错误行应显示"
        );
        assert_eq!(app.phase, AppPhase::Idle, "非运行状态收到 Error 不改阶段");
        assert!(
            app.agent.cancel_started.is_none(),
            "非运行状态收到 Error 不动取消态"
        );
        assert!(
            app.run_started.is_none(),
            "非运行状态收到 Error 不动计时起点"
        );
    }

    /// 排队消息被消费时，先落定上一轮的助手回复。
    /// 否则这条用户消息（entry）会压在仍在流式缓冲里的上一轮回复（缓冲渲染在所有 entries 之后）上方
    #[tokio::test]
    async fn claimed_input_finalizes_previous_response_first() {
        let mut app = test_app().await;
        // 上一轮回复还在流式缓冲里（followUp 消费时 loop 不发 RunSettled）
        app.main.chat.streaming_text = "上一轮的回复".into();
        app.agent.queued_inputs.push(queued("q1", "排队消息"));
        app.handle_agent_event(AgentEvent::InputClaimed {
            id: "q1".into(),
            text: "排队消息".into(),
            source: InboundSourceView::User,
        });
        assert!(
            app.main.chat.streaming_text.is_empty(),
            "上一轮回复应已落定（流式缓冲清空）"
        );
        let pos = |pred: &dyn Fn(&ChatEntry) -> bool| app.main.chat.entries.iter().position(pred);
        let resp =
            pos(&|e| matches!(e, ChatEntry::AssistantText { text, .. } if text == "上一轮的回复"))
                .expect("上一轮回复应落定为条目");
        let user = pos(&|e| matches!(e, ChatEntry::UserMessage { text } if text == "排队消息"))
            .expect("排队消息应进对话流");
        assert!(
            resp < user,
            "助手回复应排在用户消息之前: 回复@{resp} 用户@{user}"
        );
    }
    /// 静默时钟的唯一来源是事件入口：任一事件到达即视为有进展（tick 不打点，
    /// 否则时钟永远在走，「为何在等」永远不出现）
    #[tokio::test]
    async fn event_entry_resets_silence_clock() {
        let mut app = test_app().await;
        app.phase = AppPhase::Streaming;
        app.last_activity = Instant::now() - Duration::from_secs(60);
        assert!(app.stall_reason().is_some(), "静默 60 秒应给出原因");

        app.handle_agent_event(AgentEvent::TextDelta { text: "字".into() });
        assert!(app.stall_reason().is_none(), "增量到达即重新计时");
    }

    /// 重试事件落成一条等待（第几次、上限、原因、从到达起倒数），只保留到下一条
    /// 事件：再次失败的下一个 Retry 换成下一条，成功后的第一个增量结束它
    #[tokio::test]
    async fn a_retry_event_is_kept_only_until_the_next_event() {
        let mut app = test_app().await;
        app.phase = AppPhase::Streaming;
        let before = Instant::now();
        app.handle_agent_event(AgentEvent::Retry {
            attempt: 2,
            max_attempts: 5,
            delay_ms: 4_000,
            reason: "API error (status 503)".into(),
        });
        let retry = app.retry.clone().expect("重试事件落成一条等待");
        assert_eq!(
            (retry.attempt, retry.max_attempts, retry.reason.as_str()),
            (2, 5, "API error (status 503)")
        );
        assert_eq!(
            retry.secs_left(Instant::now()),
            Some(4),
            "刚到达：还要等 4 秒"
        );
        assert!(retry.since >= before, "等待从到达这一刻起算");

        app.handle_agent_event(AgentEvent::Retry {
            attempt: 3,
            max_attempts: 5,
            delay_ms: 8_000,
            reason: "again".into(),
        });
        assert_eq!(
            app.retry.as_ref().map(|retry| retry.attempt),
            Some(3),
            "再次失败：换成下一条等待"
        );

        app.handle_agent_event(AgentEvent::InputQueued {
            id: "q1".into(),
            text: "排队的话".into(),
            source: InboundSourceView::User,
            delivery: wem_protocol::wire::agent::run::DeliveryMode::Steer,
        });
        assert_eq!(
            app.retry.as_ref().map(|retry| retry.attempt),
            Some(3),
            "等待中用户发消息（InputQueued）不算结果，倒计时照旧"
        );

        app.handle_agent_event(AgentEvent::TextDelta { text: "好".into() });
        assert!(app.retry.is_none(), "重试成功后的第一个增量结束它");
    }

    /// 阶段广播到界面阶段的对应只有这一张表：每个 PhaseView 都显式落位。
    /// 循环起止与终态不改阶段——这一轮的收口只认 RunSettled / Error
    #[tokio::test]
    async fn every_phase_change_lands_on_its_own_ui_phase() {
        let mut app = test_app().await;
        for (view, expected) in [
            (PhaseView::PreparingStep, AppPhase::Thinking),
            (PhaseView::GeneratingModel, AppPhase::Streaming),
            (PhaseView::ExecutingTools, AppPhase::ExecutingTools),
        ] {
            app.phase = AppPhase::Idle;
            app.handle_agent_event(AgentEvent::PhaseChanged { phase: view });
            assert_eq!(app.phase, expected, "{view:?}");
        }

        app.handle_agent_event(AgentEvent::PhaseChanged {
            phase: PhaseView::Cancelling,
        });
        assert_eq!(app.phase, AppPhase::Cancelling);
        assert!(
            app.agent.cancel_started.is_some(),
            "监督者发起的取消也要记取消起点（超时兜底只认它）"
        );

        for view in [
            PhaseView::Initializing,
            PhaseView::Completed,
            PhaseView::Cancelled,
            PhaseView::Failed,
        ] {
            app.phase = AppPhase::Streaming;
            app.handle_agent_event(AgentEvent::PhaseChanged { phase: view });
            assert_eq!(app.phase, AppPhase::Streaming, "{view:?} 不是收工信号");
        }
    }

    /// 取消兜底走同一个收尾入口：卡在 Cancelling 超时后，流式残余、工具卡、
    /// 计时与重试一起落定，阶段回空闲，并且要请求重绘（否则「stopping」留在
    /// 屏幕上直到下一次按键）
    #[tokio::test]
    async fn cancel_timeout_settles_through_the_same_finish_path() {
        let mut app = test_app().await;
        app.phase = AppPhase::Cancelling;
        app.agent.cancel_started =
            Some(Instant::now() - CANCEL_FORCE_IDLE - Duration::from_secs(1));
        app.run_started = Some(Instant::now() - Duration::from_secs(30));
        app.retry = Some(RetryWait {
            attempt: 2,
            max_attempts: 5,
            since: Instant::now(),
            delay: Duration::from_secs(4),
            reason: "API error (status 503)".into(),
        });
        app.main.chat.streaming_text = "半句".into();
        app.main.chat.push_entry(ChatEntry::ToolCard {
            id: "c1".into(),
            name: "read_file".into(),
            args_summary: "a.md".into(),
            status: crate::app::ToolCallStatus::Running,
            result: None,
            summary: None,
            progress: None,
            started: Instant::now(),
            duration: None,
        });
        app.needs_redraw = false;

        app.poll_agent_events();

        assert_eq!(app.phase, AppPhase::Idle, "超时后回空闲");
        assert!(app.agent.cancel_started.is_none());
        assert!(app.run_started.is_none(), "本轮计时起点收掉");
        assert!(app.retry.is_none(), "重试倒计时作废");
        assert!(app.main.chat.streaming_text.is_empty(), "流式残余已落定");
        assert!(
            app.main
                .chat
                .entries
                .iter()
                .any(|e| matches!(e, ChatEntry::AssistantText { text, .. } if text == "半句")),
            "还在飞的字落成条目"
        );
        assert!(
            app.main.chat.entries.iter().any(|e| matches!(
                e,
                ChatEntry::ToolCard {
                    status: crate::app::ToolCallStatus::Error,
                    ..
                }
            )),
            "没收尾的工具卡不能留下转圈"
        );
        assert!(app.needs_redraw, "阶段变了要重绘");
    }

    /// 上下文信号自带小数字：占用的分类、预算与压缩状态直接写 env，不另发
    /// agent.context 请求——整份报告才按需查
    #[tokio::test]
    async fn context_changed_updates_the_env_without_a_request() {
        let mut app = test_app().await;
        let used = ContextUsedView {
            total: 9_000,
            system: 1_000,
            messages: 8_000,
            ..Default::default()
        };
        app.handle_agent_event(AgentEvent::ContextChanged {
            generation: 1,
            used,
            budget_tokens: 10_000,
            compact: Default::default(),
        });
        assert_eq!(app.env.used, used);
        assert_eq!(app.env.budget_tokens, 10_000);
        assert_eq!(app.env.context_percent(), Some(90));
        assert!(
            app.drain_backend_commands().is_empty(),
            "小数字随信号到，不发请求"
        );
    }

    /// 上下文信号不带 token 账：累计值与最近一次上报原样不动；服务商回报
    ///（UsageReported）才记账
    #[tokio::test]
    async fn a_context_signal_leaves_the_token_accounting_alone() {
        let mut app = test_app().await;
        app.handle_agent_event(AgentEvent::UsageReported {
            model: "deepseek-chat".into(),
            endpoint: Some("deepseek".into()),
            report: wem_protocol::UsageReport {
                input_tokens: 8_000,
                output_tokens: 100,
                cached_input_tokens: 7_000,
                cache_creation_input_tokens: 0,
            },
        });
        assert_eq!(app.env.last_cache_hit_percent(), Some(87));
        assert_eq!(app.env.total_input_tokens, 8_000);

        app.handle_agent_event(AgentEvent::ContextChanged {
            generation: 1,
            used: ContextUsedView {
                total: 9_500,
                ..Default::default()
            },
            budget_tokens: 10_000,
            compact: CompactStatus::Idle,
        });
        assert_eq!(
            app.env.last_cache_hit_percent(),
            Some(87),
            "上下文信号不动上一次上报"
        );
        assert_eq!(app.env.total_input_tokens, 8_000, "上下文信号不记 token");
        assert_eq!(app.env.context_percent(), Some(95), "占用照常更新");
    }

    /// 机器来源的 InputQueued（子 agent 待机通知、任务完成、定时唤醒）不进
    /// 用户排队区：它们既不显示也不可撤回，留下来会让 /clear 被「还有排队」
    /// 误拦、让空闲的 Esc 去取空队列（死键）
    #[tokio::test]
    async fn machine_queue_notices_do_not_count_as_user_queue() {
        let mut app = test_app().await;
        app.handle_agent_event(AgentEvent::InputQueued {
            id: "n1".into(),
            text: "[sub agent 检索员] 已回待机".into(),
            source: InboundSourceView::SubAgent {
                id: "sub-1".into(),
                name: "检索员".into(),
            },
            delivery: wem_protocol::wire::agent::run::DeliveryMode::Steer,
        });
        assert!(
            app.agent.queued_inputs.is_empty(),
            "机器通知不占用户排队区: {:?}",
            app.agent.queued_inputs
        );
        assert!(
            !app.session_has_unsettled_work(),
            "只有一条机器通知不算还有未落定工作"
        );

        app.drain_backend_commands();
        app.handle_slash_command("/clear");
        assert!(
            app.toast.is_none(),
            "/clear 不该被机器通知拦住: {:?}",
            app.toast
        );
        assert!(
            !app.drain_backend_commands().is_empty(),
            "/clear 照常发出清空会话命令"
        );

        app.handle_key(crate::tests::key(crossterm::event::KeyCode::Esc));
        assert!(
            app.landing,
            "空闲且没有用户排队时 Esc 应退回启动页，不是空取队列的死键"
        );
    }
}
