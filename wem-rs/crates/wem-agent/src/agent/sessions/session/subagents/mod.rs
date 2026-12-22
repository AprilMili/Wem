//! Session 子 Agent 池。这里放池本身（占用、恢复、名额）；其余按变化方向各占一个文件：
//! - spawn.rs：派发与造人（spawn_agent / spawn_copy_agent / fork 共用的路径）
//! - observe.rs：成员的观察任务——一轮结束（RunSettled）就回待机、落库、通知主 agent
//! - subagent_lifecycle.rs：打断、停止、释放
//! - fork.rs：克隆主 agent 成子 agent，主 agent 让出前台
//! - delivery.rs：主到子、子到主的投递，空闲子 agent 的休眠
//!
//! 子 agent 不能再派生：它们的工具面里没有 spawn 那组工具（tool_surface.rs）。
//! 子 agent 的建立、状态、收尾、通知全在这里：内核只管一个 agent 怎么跑，不为业务回调。

use std::sync::Arc;

use crate::agent::config::AgentConfig;
use crate::agent::message::MessageKind;
use crate::agent::runtime::AgentRunState;
use crate::agent::sessions::MAIN_AGENT_ID;
use tokio::sync::Mutex;

use crate::agent::message::AgentMessage;

use crate::agent::prompt::SubAgentState;
use crate::agent::runtime::{AgentRuntime, Delivered, Delivery};
use crate::agent::sessions::channels::SessionChannels;
use crate::agent::sessions::notice_bus::Notice;

use super::state::{AgentEntry, AgentTransition, Session};

mod delivery;
mod fork;
mod observe;
mod spawn;
mod subagent_lifecycle;

impl Session {
    /// 成员入表并起它的观察任务。三条入表路径（spawn、fork、装载恢复）共用：
    /// 观察任务必须随成员一起出生，晚一步就漏掉第一轮的 RunSettled
    pub(super) fn register_member(self: &Arc<Self>, agent_id: String, entry: AgentEntry) {
        let observer_cancel = entry
            .observer_cancel
            .clone()
            .expect("入表的都是子 agent，子 agent 必带观察任务的令牌；主 agent 不经这里入表");
        let stream = entry.event_tx.clone();
        self.sub_agents
            .insert(agent_id.clone(), Arc::new(Mutex::new(entry)));
        self.observe_member(agent_id, stream, observer_cancel);
    }

    /// 子 agent 的状态变化经通知总线告诉主 agent；正文从产品的文案出口取
    pub(super) async fn notify_sub_agent_state(&self, agent_id: &str, state: SubAgentState) {
        let name = self.agent_label(agent_id).await;
        let text = self.deps.prompt.sub_agent_state(state);
        self.inbox
            .notify(Notice::sub_agent_state(agent_id, name, text));
    }

    /// 池占用（已用, 上限）。agent_list 用它提示「接近上限，考虑释放」——
    /// 提醒出现在模型准备再派活的时候，而不是随便打断
    pub(crate) fn sub_pool_usage(&self) -> (usize, usize) {
        let max = crate::agent::sessions::settings::load(&self.deps.settings).max_sub_agents;
        (self.sub_count(), max)
    }

    /// 装载时的成员恢复：DB 里该会话的登记行以休眠态入成员表（不建 runtime——
    /// 唤醒时从执行流重放重建）。不做这步的话重启后模型看不到自己名下的子
    /// agent，cancel / release / 派活全部失败。事件流先认领停泊的那一份（上次
    /// 卸载时留下的，同一个纪元），没有才新建。
    ///
    /// pub(crate)：装载是集合的事（manager），恢复成员表是会话自己的事。
    pub(crate) fn restore_sub_agents(
        self: &Arc<Self>,
        rows: Vec<crate::repo::agent_repo::AgentRow>,
        mut channels: SessionChannels,
    ) {
        for row in rows {
            if row.kind != "sub" || row.status == "released" {
                continue;
            }
            let id = row.id.clone();
            if self.sub_agents.contains_key(&row.id) {
                continue;
            }
            self.register_member(
                id.clone(),
                AgentEntry {
                    runtime: None,
                    name: row.name,
                    summary: row.summary,
                    event_tx: channels.take_member_stream(&id, || self.new_member_stream(&id)),
                    last_active: std::time::Instant::now(),
                    observer_cancel: Some(tokio_util::sync::CancellationToken::new()),
                    transition: None,
                },
            );
        }
    }

    /// 池容量判据（spawn / fork 共用）：待机 + 运行 + 休眠都占名额，
    /// 到顶就返回「先释放一个再 action」的拒绝文案。
    /// with_hint = 附上可释放候选清单——spawn 的报错读的人是模型，它接着
    /// 就要动手释放，清单省掉一次 agent_list；fork 由界面发起，清单是噪音
    async fn ensure_sub_pool_slot(&self, action: &str, with_hint: bool) -> Result<(), String> {
        let (used, max) = self.sub_pool_usage();
        if used < max {
            return Ok(());
        }
        let mut text = format!("子 agent 池已满（{used}/{max}）：先释放一个再{action}");
        if with_hint {
            text.push_str("。可优先释放：\n");
            text.push_str(&self.release_candidates_hint().await);
        }
        Err(text)
    }

    /// 可释放候选清单：已休眠的排最前（名额一样，唤醒成本最低），
    /// 其次空闲最久的。只取前几个——报错里列二十行没人读
    async fn release_candidates_hint(&self) -> String {
        let entries: Vec<(String, Arc<Mutex<AgentEntry>>)> = self
            .sub_agents
            .iter()
            .map(|e| (e.key().clone(), e.value().clone()))
            .collect();
        let mut rows: Vec<(bool, u64, String)> = Vec::new();
        for (id, entry) in entries {
            let entry = entry.lock().await;
            let hibernated = entry.runtime.is_none();
            let idle_min = entry.last_active.elapsed().as_secs() / 60;
            let label = if entry.name.is_empty() {
                format!("- {id}")
            } else {
                format!("- {} ({id})", entry.name)
            };
            rows.push((hibernated, idle_min, label));
        }
        rows.sort_by_key(|(hibernated, idle_min, _)| (!*hibernated, std::cmp::Reverse(*idle_min)));
        rows.iter()
            .take(5)
            .map(|(hibernated, idle_min, label)| {
                if *hibernated {
                    format!("{label}（已休眠）")
                } else {
                    format!("{label}（空闲 {idle_min}m）")
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}
