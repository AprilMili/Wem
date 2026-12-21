//! 子 agent 的收尾：跑完回待机、打断、停止、释放，以及让清理脱离调用方 future 的 run_detached。

use super::*;

impl Session {
    /// 给子 agent 起一个执行（spawn 出生 / 派活 / 唤醒后复用）。
    /// 跑完统一走 complete_sub_agent 回待机
    /// 子 agent 一轮跑完的回调：Runtime 回待机（Idle），成员保留
    pub(super) fn sub_done_callback(self: &Arc<Self>, agent_id: &str) -> DoneCallback {
        let session = self.clone();
        let agent_id = agent_id.to_string();
        Arc::new(move |completion| {
            let session = session.clone();
            let agent_id = agent_id.clone();
            Box::pin(async move { session.complete_sub_agent(&agent_id, completion).await })
        })
    }

    /// 子 agent 结束一轮任务：Runtime 回到 Idle，成员继续保留。
    /// 取消或释放已经开始时，由对应操作负责收尾，这里直接跳过。
    pub async fn complete_sub_agent(self: &Arc<Self>, agent_id: &str, completion: RunCompletion) {
        let Some(entry) = self
            .sub_agents
            .get(agent_id)
            .map(|entry| entry.value().clone())
        else {
            return;
        };
        let mut entry = entry.lock().await;
        if entry.transition.is_some() {
            return;
        }
        let Some(runtime) = entry.runtime.clone() else {
            return;
        };
        let result = completion.result;
        // 摘要 = 最后一条 assistant 文本的尾部（没有则提示无输出）
        let summary = {
            let cm = runtime.lock().await.context_manager.clone();
            let messages = cm.messages().await;
            messages
                .iter()
                .rev()
                .find(|m| m.kind() == &MessageKind::Assistant)
                .and_then(|m| m.text_content().map(str::to_string))
                .map(|t| crate::text::truncate_chars(t.trim(), 400))
                .unwrap_or_else(|| "(无文本输出)".into())
        };
        // 摘要读取有 await，之后重新取运行锁并校验代数。从这里到任务表、
        // 成员表、DB 落定期间运行锁不释放，新的投递无法插进半提交状态。
        let mut rt = runtime.lock().await;
        if rt.run_generation != completion.generation {
            return;
        }
        entry.last_active = std::time::Instant::now();
        // 名字查询（agent_label）要拿成员锁，先放行；之后的落定由运行锁守着
        drop(entry);
        // 执行收尾设了 Completed，这里覆盖回 Idle（子 agent 的常态是待机）
        rt.set_state(AgentRunState::Idle);
        // 失败兜底：子 agent 对主 agent 的承诺是「结果经 send_to_main 到达」。
        // run 半途失败（如 provider 连续 5xx）时没有谁兜底。
        // 父侧只能靠人肉发现「没回话」。
        // 本轮还没汇报过的失败走同一条通知路补一条讣告。
        // 已汇报过的失败不再打扰，主动中止到不了这里（transition 挡）
        let unreported_failure = match &result {
            Err(reason) if !rt.sent_to_main_this_run() => Some(reason.clone()),
            _ => None,
        };
        let outcome_summary = match &result {
            Ok(()) => summary.clone(),
            Err(reason) => {
                crate::text::truncate_chars(&format!("失败：{reason}\n{summary}"), 1_000)
            }
        };
        // 持久登记更新为待机（状态列随生命周期走，不再是终态）；失败原因
        // 同时留在 outcome_summary，重启后仍能区分“没输出”与“执行失败”。
        if let Some(db) = self.deps.db.as_ref() {
            crate::repo::agent_repo::update_status(
                db,
                agent_id,
                AgentRunState::Idle.as_str(),
                &outcome_summary,
            );
        }
        drop(rt);
        self.signal_metadata();
        if let Some(reason) = unreported_failure {
            let name = self.agent_label(agent_id).await;
            self.inbox.notify(
                crate::agent::sessions::notice_bus::Notice::sub_agent_report(
                    agent_id,
                    name,
                    format!(
                        "子 agent run 失败，任务未完成：{reason}\n它已回待机；需要的话用 \
                     send_to_sub_agent 唤醒它继续，或 release_agent 释放。"
                    ),
                ),
            );
        }
    }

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
    /// 落回空闲（上下文与成员都在，之后照样能派活），并回一条通知给主 agent——
    /// 被打断的那一轮不会再有结果交回，不通知它就会一直等。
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
        let name = self.agent_label(&agent_id).await;
        self.inbox.notify(
            crate::agent::sessions::notice_bus::Notice::sub_agent_report(
                &agent_id,
                name,
                "当前这一轮已被主 agent 打断（未回报结果）。它已回待机、上下文保留：\
                 要它继续就再派活（send_to_sub_agent），不要了就 release_agent 释放。"
                    .to_string(),
            ),
        );
        Ok(())
    }

    /// 打断在跑的那一轮：置 Cancel 过渡 → 取消本轮令牌 → 等本轮退出 → 复位过渡
    /// 并置空闲。返回 true = 确实打断了一轮；false = 它没在跑（待机 / 休眠 /
    /// 正在被释放或启动），什么都没动。调用方决定这是报错（模型工具）还是安静
    /// 返回（RPC）
    async fn interrupt_running_turn(&self, agent_id: &str, entry: &Arc<Mutex<AgentEntry>>) -> bool {
        let (runtime, run) = {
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
            (runtime, entry.run.clone())
        };
        runtime.lock().await.cancel.cancel();
        if let Some(run) = run {
            run.wait().await;
        }
        let mut entry = entry.lock().await;
        if entry.transition != Some(AgentTransition::Cancel) {
            return false;
        }
        entry.transition = None;
        entry.last_active = std::time::Instant::now();
        // 收尾回调被过渡挡住（见 complete_sub_agent），状态归位要在这里做：
        // 打断后它就是待机，不是停在一轮的终态上
        runtime.lock().await.set_state(AgentRunState::Idle);
        if let Some(db) = self.deps.db.as_ref() {
            crate::repo::agent_repo::update_status(
                db,
                agent_id,
                AgentRunState::Idle.as_str(),
                "被主 agent 中止",
            );
        }
        drop(entry);
        self.signal_metadata();
        true
    }

    /// 释放子 agent：阻断新投递，取消并等待当前 Run，再销毁运行时、
    /// 移出成员表。日志保留为归档。agent_id 可传 id 或名字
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
        let (summary, runtime, run) = {
            let mut entry = entry.lock().await;
            entry.transition = Some(AgentTransition::Release);
            (
                entry.summary.clone(),
                entry.runtime.clone(),
                entry.run.clone(),
            )
        };
        if let Some(rt) = runtime.as_ref() {
            rt.lock().await.cancel.cancel();
        }
        if let Some(run) = run {
            run.wait().await;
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
            crate::repo::agent_repo::release_agent(db, &agent_id, &summary)?;
        }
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
