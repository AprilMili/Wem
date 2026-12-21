//! 收件箱 — 投递给 agent 的输入：谁发的、什么时候生效、排队时是什么样；
//! 以及排队区本身与请求幂等账。
//!
//! 排队、按时机出队、升级到下一步、幂等对账全在这里；起不起轮是运行时的事
//!（runtime/agent.rs 的 deliver 只在空闲时起轮）。内核只认「一条输入 +
//! 优先级 + 投递时机 + 出线要用的事实」——来源有哪几档（用户/任务/汇报…）
//! 是业务词汇，由业务在投递前翻成这里的形状。出线的那一份在 wem-protocol
//! 的 wire/agent/run，由 daemon 投影。

use std::collections::VecDeque;

use crate::agent::message::AgentMessage;

/// 来源的业务事实（投递前由业务算好）：种类名是出线查表的键，内核只搬运。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputOrigin {
    /// 种类名（业务词汇）：出线投影按它认，内核不解释
    pub kind: String,
    /// 业务身份（任务 id、另一个 agent 的 id 这类）：内核只搬运，不认识它
    pub id: Option<String>,
    /// 显示名（可缺）：内核只搬运，不认识它
    pub display_name: Option<String>,
}

/// 投递档位：这条输入最早什么时候能进窗口
/// Serialize：排队账由业务的记录实现落盘，重启恢复按它判投递时机
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryTiming {
    /// 并入当前轮：下一个 step 边界
    NextStep,
    /// 等本轮结束：模型不再要工具时；队列非空就续跑
    #[default]
    NextTurn,
}

/// 排队区的一条输入：条目 + 优先级 + 时机 + 出线要用的事实。
/// 排序按 priority（越小越先消费），投递按 timing，事件与展示按 origin。
#[derive(Debug, Clone)]
pub struct QueuedInput {
    pub message: AgentMessage,
    /// 队列内排序权重：越小越先被消费（各档的取值是业务词汇）
    pub priority: u8,
    pub timing: DeliveryTiming,
    pub origin: InputOrigin,
}

/// 待投递的消息：入队形状（内容 / 优先级 / 时机 / 来源事实）+ 入队账 id。
/// 所有来源共用这一条队列（统一管理），投递点只有一个（step 边界）
#[derive(Debug, Clone)]
pub struct PendingMessage {
    /// 入队账（InputQueued）的 id——出队对账与崩溃恢复重投的凭据
    pub id: String,
    pub input: QueuedInput,
}

/// 收件箱：排队区 + 请求幂等账。
#[derive(Default)]
pub struct Inbox {
    /// 待投递队列（忙时投递）：一条队列，条目自带投递时机。
    /// 排队与投递各自落账（InputQueued / InputClaimed），崩溃恢复靠重放
    pending: VecDeque<PendingMessage>,
    /// 请求幂等账：active 那条与最近处理过的若干条
    ledger: RequestLedger,
}

impl Inbox {
    /// 收下一条待投递的消息：入队，返回排队位次（1-based；「已排队：第 N 位」提示用）
    pub fn enqueue(&mut self, message: PendingMessage) -> usize {
        // 按来源优先级插入，同级保序（FIFO）。用户输入不会被机器事件
        // 甩到后面，也不必等它们先清空——同一边界内只是先后顺序
        let priority = message.input.priority;
        let at = self
            .pending
            .iter()
            .position(|p| p.input.priority > priority)
            .unwrap_or(self.pending.len());
        self.pending.insert(at, message);
        at + 1
    }

    pub fn dequeue(&mut self, id: &str) -> Option<PendingMessage> {
        let pos = self.pending.iter().position(|x| x.id == id)?;
        self.pending.remove(pos)
    }

    /// 取走「并入当前轮」的条目（step 边界；其余保持原序留在队列）
    pub fn claim_next_step(&mut self) -> Vec<PendingMessage> {
        self.claim_if(|t| t == DeliveryTiming::NextStep)
    }

    /// 取走全部待投递条目（本轮终止判定用；非空则不结算、续跑）。
    /// 两个档位一起取：模型已给出最终回答时，「并入当前轮」的条目若没赶上
    /// 最后一个 step 边界，同样代表用户要接着说——不兜底就会滞留到下次发送
    pub fn drain(&mut self) -> Vec<PendingMessage> {
        self.pending.drain(..).collect()
    }

    /// 按档位取件：命中的按序取走，其余保持原序留下
    fn claim_if(&mut self, take: impl Fn(DeliveryTiming) -> bool) -> Vec<PendingMessage> {
        let mut taken = Vec::new();
        let mut rest = VecDeque::new();
        for item in self.pending.drain(..) {
            if take(item.input.timing) {
                taken.push(item)
            } else {
                rest.push_back(item)
            }
        }
        self.pending = rest;
        taken
    }

    /// 空闲起新轮前调用：把队列里积压的条目全部提前到「下一个 step 边界」——
    /// 它们比刚进来的这条更早，随本轮一起被消费（abort 保留的条目据此
    /// 在下次显式 send 时按序生效）
    pub fn promote_all_to_next_step(&mut self) {
        for item in self.pending.iter_mut() {
            item.input.timing = DeliveryTiming::NextStep;
        }
    }

    pub fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    pub fn len(&self) -> usize {
        self.pending.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &PendingMessage> {
        self.pending.iter()
    }

    /// 幂等对账键（只用户消息有）：忙时入队不碰它，起轮才记——「正在处理的请求」是轮一级的事实
    pub fn begin_request(&mut self, request_id: Option<String>) {
        self.ledger.begin(request_id);
    }

    pub fn active_request_id(&self) -> Option<&str> {
        self.ledger.active()
    }

    /// 同一 request_id 最近处理过：重投到此为止
    pub fn is_request_processed(&self, request_id: &str) -> bool {
        self.ledger.is_processed(request_id)
    }

    pub fn finish_request(&mut self) {
        self.ledger.finish();
    }
}

// ─── 请求幂等账 ────────────────────────────────────────────────────

/// 最近处理过的 request_id 保留条数：客户端重连补发只回看最近这几条
const MAX_RECENT_REQUEST_IDS: usize = 128;

/// 请求幂等账 —— 同一个 request_id 还在这台 runtime 的账上就到此为止。
///
/// 两笔账：正在跑的那一条（active）与最近处理过的若干条（recent）。判定只在这里，
/// 调用方不各自比较字符串
#[derive(Default)]
pub struct RequestLedger {
    active: Option<String>,
    recent: VecDeque<String>,
}

impl RequestLedger {
    /// None = 这条不带幂等 id
    pub fn begin(&mut self, request_id: Option<String>) {
        self.active = request_id;
    }

    pub fn active(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn is_processed(&self, request_id: &str) -> bool {
        self.recent.iter().any(|id| id == request_id)
    }

    pub fn finish(&mut self) {
        let Some(request_id) = self.active.take() else {
            return;
        };
        if self.recent.iter().any(|id| id == &request_id) {
            return;
        }
        self.recent.push_back(request_id);
        while self.recent.len() > MAX_RECENT_REQUEST_IDS {
            self.recent.pop_front();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str, priority: u8, timing: DeliveryTiming) -> PendingMessage {
        PendingMessage {
            id: id.to_string(),
            input: QueuedInput {
                message: AgentMessage::user(id),
                priority,
                timing,
                origin: InputOrigin {
                    kind: "user".into(),
                    id: None,
                    display_name: None,
                },
            },
        }
    }

    fn ids(items: &[PendingMessage]) -> Vec<&str> {
        items.iter().map(|item| item.id.as_str()).collect()
    }

    /// step 边界只取「并入当前轮」的：命中按入队序取走，「等本轮结束」原序留着
    #[test]
    fn claim_next_step_takes_steer_entries_in_order_and_leaves_follow_ups() {
        let mut inbox = Inbox::default();
        inbox.enqueue(entry("a", 1, DeliveryTiming::NextTurn));
        inbox.enqueue(entry("b", 1, DeliveryTiming::NextStep));
        inbox.enqueue(entry("c", 1, DeliveryTiming::NextTurn));
        inbox.enqueue(entry("d", 1, DeliveryTiming::NextStep));

        let claimed = inbox.claim_next_step();
        assert_eq!(ids(&claimed), vec!["b", "d"], "steer 按入队序取走");
        assert_eq!(
            claimed[0].input.message.text_content(),
            Some("b"),
            "取走的是完整消息"
        );

        let left: Vec<(&str, DeliveryTiming)> = inbox
            .iter()
            .map(|item| (item.id.as_str(), item.input.timing))
            .collect();
        assert_eq!(
            left,
            vec![
                ("a", DeliveryTiming::NextTurn),
                ("c", DeliveryTiming::NextTurn)
            ],
            "followUp 原序留下且档位不变"
        );

        // 只剩「等本轮结束」时 step 边界无事可做：空取也不许动队列
        assert!(inbox.claim_next_step().is_empty(), "没有 steer 就不取");
        assert_eq!(inbox.len(), 2, "空取不动队列");
    }

    /// 终止判定两档一起取：收尾窗口里没赶上 step 边界的 steer 也要一起带走
    #[test]
    fn drain_takes_both_tiers_in_order_then_empties() {
        let mut inbox = Inbox::default();
        inbox.enqueue(entry("a", 1, DeliveryTiming::NextStep));
        inbox.enqueue(entry("b", 1, DeliveryTiming::NextTurn));
        inbox.enqueue(entry("c", 1, DeliveryTiming::NextStep));

        let drained = inbox.drain();
        assert_eq!(
            ids(&drained),
            vec!["a", "b", "c"],
            "两档混排按入队序一次取尽"
        );
        assert!(inbox.is_empty(), "取完队列清空");
        assert!(inbox.drain().is_empty(), "再取为空");
    }

    /// 队列按来源优先级插入、同级保序：任务完成与定时唤醒排在用户输入之前
    ///（它们是模型正在等的答案），同类之间保持先来先到
    #[test]
    fn enqueue_orders_by_source_priority_and_keeps_order_within_a_priority() {
        let mut inbox = Inbox::default();
        inbox.enqueue(entry("user-1", 1, DeliveryTiming::NextStep));
        inbox.enqueue(entry("task-1", 0, DeliveryTiming::NextStep));
        inbox.enqueue(entry("user-2", 1, DeliveryTiming::NextStep));
        inbox.enqueue(entry("timer-1", 0, DeliveryTiming::NextStep));

        let order: Vec<String> = inbox
            .claim_next_step()
            .into_iter()
            .map(|item| item.id)
            .collect();
        assert_eq!(
            order,
            vec!["task-1", "timer-1", "user-1", "user-2"],
            "机器事件在前（同类保序），用户输入在后（同类保序）"
        );
    }

    /// 起新一轮时整队提前到下一步，条目顺序不变
    #[test]
    fn promote_moves_every_entry_to_next_step_in_place() {
        let mut inbox = Inbox::default();
        inbox.enqueue(entry("a", 1, DeliveryTiming::NextTurn));
        inbox.enqueue(entry("b", 1, DeliveryTiming::NextTurn));
        inbox.promote_all_to_next_step();
        assert_eq!(ids(&inbox.claim_next_step()), vec!["a", "b"]);
    }

    /// 幂等账：正在跑的那条与已处理过的都算「在账上」，处理完只记一次
    #[test]
    fn a_finished_request_is_remembered_and_duplicates_stop_at_the_ledger() {
        let mut inbox = Inbox::default();
        inbox.begin_request(Some("req-1".into()));
        assert_eq!(inbox.active_request_id(), Some("req-1"));
        assert!(!inbox.is_request_processed("req-1"), "还在跑，不算处理过");

        inbox.finish_request();
        assert_eq!(inbox.active_request_id(), None);
        assert!(inbox.is_request_processed("req-1"), "处理完就在账上");

        inbox.begin_request(Some("req-1".into()));
        inbox.finish_request();
        assert!(inbox.is_request_processed("req-1"));
    }
}
