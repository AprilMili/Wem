//! 子 agent 的打断、停止、释放，以及让清理脱离调用方 future 的 run_detached。
//! 跑完回待机不在这里：那一轮由 observe.rs 的观察任务收尾。

use super::observe::SettlementWatch;
use super::*;
use crate::agent::runtime::RunOutcome;

impl Session {
    /// 中止子 agent 当前任务（session.cancel_sub_agent RPC）：取消并等待当前
    /// Run 退出，再回待机。没在跑就安静返回（客户端连点两下不该报错）。
    /// agent_id 可传 id 或名字
    pub async fn cancel_sub_agent(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let session = self.clone();
        let needle = agent_id.to_string();
        run_detached("子 agent 取消", async move {
            session.cancel_sub_agent_inner(&needle).await
        })
        .await
    }

    async fn cancel_sub_agent_inner(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭".to_string())?;
        let agent_id = self
            .resolve_agent(agent_id)
            .await
            .ok_or_else(|| format!("子 agent {agent_id} 不存在（传 id 或名字）"))?;
        let Some(entry) = self
            .sub_agents
            .get(&agent_id)
            .map(|entry| entry.value().clone())
        else {
            return Err(format!("子 agent {agent_id} 不存在"));
        };
        self.interrupt_running_turn(&agent_id, &entry).await;
        Ok(())
    }

    /// 打断子 agent 正在跑的那一轮（stop_sub_agent 工具）：取消令牌、等本轮退出、
    /// 落回空闲（上下文与成员都在，之后照样能派活），并回一条状态通知给主 agent
    ///
    /// 没在跑（待机 / 休眠 / 正在释放）是明确的错误，不是静默成功：这个只打断
    /// 一轮，删成员腾池位是 release_agent 的事。agent_id 可传 id 或名字
    pub async fn stop_sub_agent(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let session = self.clone();
        let needle = agent_id.to_string();
        run_detached("子 agent 打断", async move {
            session.stop_sub_agent_inner(&needle).await
        })
        .await
    }

    async fn stop_sub_agent_inner(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭".to_string())?;
        let agent_id = self
            .resolve_agent(agent_id)
            .await
            .ok_or_else(|| format!("子 agent {agent_id} 不存在（传 id 或名字）"))?;
        let Some(entry) = self
            .sub_agents
            .get(&agent_id)
            .map(|entry| entry.value().clone())
        else {
            return Err(format!("子 agent {agent_id} 不存在"));
        };
        if !self.interrupt_running_turn(&agent_id, &entry).await {
            return Err(format!(
                "子 agent {agent_id} 现在没在跑：要派活用 send_to_sub_agent；要把它删掉腾池位用 release_agent"
            ));
        }
        self.notify_sub_agent_state(&agent_id, SubAgentState::Interrupted)
            .await;
        Ok(())
    }

    /// 打断在跑的那一轮：置 Cancel 过渡 → 取消本轮令牌 → 等这一轮的 RunSettled →
    /// 复位过渡并置空闲。返回 true = 确实打断了一轮；false = 它没在跑（待机 / 休眠 /
    /// 正在被释放或启动），或在取消落到之前自己跑完了（那一轮归观察者收尾）。
    /// 调用方决定这是报错（模型工具）还是安静返回（RPC）
    async fn interrupt_running_turn(&self, agent_id: &str, entry: &Arc<Mutex<AgentEntry>>) -> bool {
        // 先订阅再判忙：判忙到取消之间那一轮可能自己结束，后订阅就漏掉它的 RunSettled
        let mut settlement = {
            let entry = entry.lock().await;
            SettlementWatch::subscribe(&entry.event_tx)
        };
        let runtime = {
            let mut entry = entry.lock().await;
            if entry.transition.is_some() {
                return false;
            }
            let Some(runtime) = entry.runtime.clone() else {
                return false;
            };
            // 在跑 = 运行时忙（Running / WaitingForUser）。待机（Idle / Settled）与
            // 休眠都不算：那两档没有能打断的一轮
            if !runtime.lock().await.is_busy() {
                return false;
            }
            entry.transition = Some(AgentTransition::Cancel);
            runtime
        };
        runtime.lock().await.cancel.cancel();
        let outcome = settlement.next_outcome(&runtime).await;
        let mut entry = entry.lock().await;
        if entry.transition != Some(AgentTransition::Cancel) {
            return false;
        }
        entry.transition = None;
        // 只有确实被取消才归位；自己跑完的那一轮归观察者收尾，状态与落库都是它的。
        // 流关闭（会话销毁）等不到结局：取消已经发出，按打断处理
        match outcome {
            Some(RunOutcome::Cancelled) | None => {}
            Some(_) => return false,
        }
        entry.last_active = std::time::Instant::now();
        // 续跑可能已经把状态置回 Running：覆盖它会让两轮并发写同一份上下文，只在它不忙时归位
        let idle = {
            let mut rt = runtime.lock().await;
            let idle = !rt.is_busy();
            if idle {
                rt.set_state(AgentRunState::Idle);
            }
            idle
        };
        // 打断方已发 Interrupted：成员仍是待机。名下有任务时，它们若也被终止
        // （取消不发通知），那条「已回待机」由任务终态回调按欠账补
        if idle {
            entry.pending_standby = !self.tasks.list_active_for_agent(agent_id).is_empty();
        }
        // 落库只留 entry 锁（同 settle_member_run）：投递起轮要先拿这把锁。
        // 续跑在跑时这一行归下一轮的收尾写——现在写 idle 会盖掉它
        if idle && let Some(db) = self.deps.db.as_ref() {
            entry.summary = "被主 agent 中止".to_string();
            crate::repo::agent_repo::update_summary_and_status(
                db,
                agent_id,
                AgentRunState::Idle.as_str(),
                &entry.summary,
            );
        }
        drop(entry);
        self.signal_metadata();
        true
    }

    /// 释放子 agent：阻断新投递，取消并等待当前 Run，再移出成员表、停掉它的观察任务。
    /// 日志保留为归档。agent_id 可传 id 或名字
    pub async fn release_sub_agent(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let session = self.clone();
        let needle = agent_id.to_string();
        run_detached("子 agent 释放", async move {
            session.release_sub_agent_inner(&needle).await
        })
        .await
    }

    async fn release_sub_agent_inner(self: &Arc<Self>, agent_id: &str) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭".to_string())?;
        let agent_id = self
            .resolve_agent(agent_id)
            .await
            .ok_or_else(|| format!("子 agent {agent_id} 不存在（传 id 或名字）"))?;
        let Some(entry) = self
            .sub_agents
            .get(&agent_id)
            .map(|entry| entry.value().clone())
        else {
            return Err(format!("子 agent {agent_id} 不存在"));
        };
        let mut settlement = {
            let mut entry = entry.lock().await;
            entry.transition = Some(AgentTransition::Release);
            SettlementWatch::subscribe(&entry.event_tx)
        };
        let runtime = entry.lock().await.runtime.clone();
        if let Some(runtime) = runtime.as_ref() {
            let was_busy = {
                let mut rt = runtime.lock().await;
                // 成员要没了：排队输入没有收件人，先清掉；续跑的条件（队列非空）也因此不成立
                let _ = rt.inbox.drain();
                let busy = rt.is_busy();
                rt.cancel.cancel();
                busy
            };
            if was_busy {
                settlement.next_outcome(runtime).await;
            }
        }
        // 任务跟着 agent 走，agent 亡任务亡：释放前终止它名下所有
        // 还在跑的后台命令——不留孤儿进程（进程的 OS 生命周期
        // 不比 agent 的会话生命周期长）
        let owned: Vec<_> = self
            .tasks
            .list()
            .into_iter()
            .filter(|task| task.agent_id == agent_id && !task.status.is_terminal())
            .collect();
        for task in &owned {
            if let Some(stop) = &task.stop {
                let _ = stop.stop().await;
            }
        }
        if let Some(db) = self.deps.db.as_ref() {
            if let Err(error) = crate::repo::agent_repo::release_agent(db, &agent_id) {
                // 没释放成：过渡必须摘掉，否则这个成员之后的投递全被「正在关闭」挡住
                entry.lock().await.transition = None;
                return Err(error);
            }
        }
        // 叫醒主 agent：这个成员没了，它不能再给这个名字派活
        self.notify_sub_agent_state(&agent_id, SubAgentState::Released)
            .await;
        entry
            .lock()
            .await
            .observer_cancel
            .as_ref()
            .expect("释放只作用于子 agent，它的观察任务令牌必在")
            .cancel();
        let _pool = self.sub_pool_lock.lock().await;
        self.sub_agents.remove(&agent_id);
        self.signal_metadata();
        Ok(())
    }
}

/// 在独立任务里跑完一次登记 / 清理，再等它结束。
///
/// 这一层不是为了把 async 块包得好看：清理必须脱离调用方 future 的生命周期
/// 完成。取消与释放先把 transition 置成 Cancel / Release，再取消并等这一轮
/// 退出，最后复位。如果这些步骤直接挂在调用方的 future 上，调用方（RPC 请求 /
/// 工具执行）被取消时清理就停在取消点——transition 永远挂在 Cancel / Release
/// 上，这个成员之后的投递与休眠扫描全被「正在关闭或启动」挡住。
pub(super) async fn run_detached<T>(
    label: &str,
    work: impl std::future::Future<Output = Result<T, String>> + Send + 'static,
) -> Result<T, String>
where
    T: Send + 'static,
{
    // 独立任务的 panic 不会传播到调用方，只能在这一层翻成错误
    tokio::spawn(work)
        .await
        .map_err(|error| format!("{label}任务异常退出: {error}"))?
}
