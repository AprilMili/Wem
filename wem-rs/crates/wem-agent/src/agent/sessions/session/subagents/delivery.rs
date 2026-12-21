//! 投递与休眠：主到子、子到主的消息怎么进上下文，空闲的子 agent 怎么休眠。

use super::*;

impl Session {
    /// 空闲休眠扫描（单个会话）：Idle 且超过 timeout → 真休眠（销毁 runtime，
    /// 释放内存）。配置在 agents，对话在 agent_messages，唤醒时
    /// 从流重放。由 watchers 的定时循环调用
    pub async fn hibernate_idle_sub_agents(&self, timeout: std::time::Duration) {
        let Some(_lease) = self.work_lease().await else {
            return;
        };
        let candidates: Vec<(String, Arc<Mutex<AgentEntry>>)> = self
            .sub_agents
            .iter()
            .map(|entry| (entry.key().clone(), entry.value().clone()))
            .collect();
        let mut changed = false;
        for (key, entry) in candidates {
            let (runtime, run) = {
                let entry = entry.lock().await;
                if entry.transition.is_some() || entry.last_active.elapsed() < timeout {
                    continue;
                }
                let Some(runtime) = entry.runtime.clone() else {
                    continue;
                };
                (runtime, entry.run.clone())
            };
            // 非阻塞判断这一轮是否真的跑完。
            // 等待语义会把整轮扫描钉在第一个候选上（run 句柄在正常收尾后不会从成员表清掉，不能按「有没有句柄」判断）。
            // 一旦卡住，后面的 agent 就再也不会被检查。
            // 表现正是「空闲很久也没休眠」
            if run.as_ref().is_some_and(|handle| !handle.is_done()) {
                continue;
            }
            // 有后台任务在跑就不是「真空闲」：休眠会销毁 runtime，而任务完成
            // 通知还要送到它这里——先等任务收束，下一轮扫描再看
            if self
                .tasks
                .list()
                .iter()
                .any(|task| task.agent_id == key && !task.status.is_terminal())
            {
                continue;
            }
            let mut entry = entry.lock().await;
            if entry.transition.is_some()
                || !entry
                    .runtime
                    .as_ref()
                    .is_some_and(|current| Arc::ptr_eq(current, &runtime))
            {
                continue;
            }
            // 复查必须在这把 entry 锁里做：deliver_to_sub_agent 全程持 entry 锁、
            // 加锁顺序同为 entry → runtime。
            // 若先在外面复查、再进来摘除，中间刚落的一轮会被连 runtime 一起摘掉，而它仍持有 Arc 在跑。
            // 之后投递又按「休眠唤醒」重建第二份 runtime，同一 agent 的历史被两处并发写
            {
                let rt = runtime.lock().await;
                if !rt.is_quiescent() {
                    continue;
                }
            }
            if entry.run.as_ref().is_some_and(|handle| !handle.is_done()) {
                continue;
            }
            entry.runtime = None;
            entry.run = None;
            changed = true;
            tracing::info!(agent = %key, "子 agent 空闲休眠：runtime 已释放，唤醒时从执行流重放");
            if let Some(db) = self.deps.db.as_ref() {
                crate::repo::agent_repo::update_status(db, &key, "hibernated", "");
            }
        }
        if changed {
            self.signal_metadata();
        }
    }

    /// 主 agent 给子 agent 派活 / 追加指令（send_to_sub_agent 主→子方向）。
    /// 透明处理三种现场：运行中追加指令、Idle 起执行派活、
    /// Hibernated 从流重放重建 runtime 再派活。唤醒对上层透明
    pub async fn send_to_sub_agent(
        self: &Arc<Self>,
        agent_id: &str,
        text: &str,
    ) -> Result<(), String> {
        self.deliver_to_sub_agent(
            agent_id,
            crate::agent::sessions::notice_bus::Notice::user(text.to_string()),
        )
        .await
    }

    pub(crate) async fn deliver_to_sub_agent(
        self: &Arc<Self>,
        agent_id: &str,
        notice: crate::agent::sessions::notice_bus::Notice,
    ) -> Result<(), String> {
        let run_lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能投递子 agent".to_string())?;
        let agent_id = self
            .resolve_agent(agent_id)
            .await
            .ok_or_else(|| format!("子 agent {agent_id} 不存在（传 id 或名字）"))?;
        let entry = self
            .sub_agents
            .get(&agent_id)
            .map(|entry| entry.value().clone())
            .ok_or_else(|| format!("子 agent {agent_id} 不存在"))?;
        let mut entry = entry.lock().await;
        if entry.transition.is_some() {
            return Err(format!("子 agent {agent_id} 正在关闭或启动"));
        }
        use crate::agent::inbox::DeliveryTiming;
        // 统一入口投递：忙则入队等边界、空闲则起一轮。不再直插上下文——
        // 直插会落进「tool_use 已落、tool_result 未落」的执行窗口，撞散配对
        // 与主 agent 同一判据：周期进度只入队；静默保底提醒会叫醒空闲
        // 子 agent，让它有机会检查或停止卡住的任务
        let wake = notice.wakes();
        let on_done = Some(self.sub_done_callback(&agent_id));
        // 注入消息统一由 Notice::to_message 构造（与主 agent 投递路径同一份拼写）
        let msg = notice.to_message();
        // 摘要取注入文本的头部（带来源标签）——msg 随投递按值移走，先取出
        let summary_text = msg.text_content().unwrap_or_default().to_string();

        let runtime = entry.runtime.clone();
        let outcome = if let Some(runtime) = runtime {
            // 忙闲判据与 deliver 同源（is_busy）：完成回调把子 agent 归位
            // Idle 前有一个短暂的 Settled 窗口，按 state == Idle 会误判成
            // 忙而改走 Steer——消息进了队列却没有轮在跑，晾到下次投递
            let mode = if !runtime.lock().await.is_busy() {
                DeliveryTiming::NextTurn
            } else {
                DeliveryTiming::NextStep
            };
            AgentRuntime::deliver(
                &runtime,
                &self.id,
                Delivery {
                    input: notice.source.clone().queued(msg, mode),
                    request_id: None,
                    on_done,
                    run_lease: Some(run_lease),
                    wake,
                },
            )
            .await?
        } else {
            // 休眠：从 agents 恢复配置、重放消息历史恢复窗口，再走统一入口。
            let history = self.deps.agent_message_log(&agent_id);
            let config = self
                .deps
                .db
                .as_ref()
                .and_then(|db| crate::repo::agent_repo::get_config(db, &agent_id))
                .ok_or_else(|| format!("子 Agent {agent_id} 缺少当前配置"))?;
            let viewed = history.effective_messages()?;
            let runtime = self
                .build_sub_runtime(
                    agent_id.clone(),
                    config,
                    viewed,
                    Arc::new(entry.event_tx.clone()),
                )
                .await
                .runtime()
                .clone();
            let outcome = AgentRuntime::deliver(
                &runtime,
                &self.id,
                Delivery {
                    input: notice.source.clone().queued(msg, DeliveryTiming::NextTurn),
                    request_id: None,
                    on_done,
                    run_lease: Some(run_lease),
                    wake,
                },
            )
            .await?;
            entry.runtime = Some(runtime);
            outcome
        };

        let started = matches!(&outcome, Delivered::Started(_));
        if let Delivered::Started(run) = outcome {
            entry.run = Some(run);
        }
        if started {
            entry.summary = crate::text::truncate_chars(summary_text.trim(), 80);
            entry.last_active = std::time::Instant::now();
            if let Some(db) = self.deps.db.as_ref() {
                crate::repo::agent_repo::update_summary_and_status(
                    db,
                    &agent_id,
                    AgentRunState::Running.as_str(),
                    &entry.summary,
                    "",
                );
            }
        }
        self.signal_metadata();
        Ok(())
    }

    /// 子 agent 发消息给主 agent（send_to_main 子→主方向）：
    /// 询问或通告结束。注入主 agent 上下文
    pub async fn sub_send_to_main(
        self: &Arc<Self>,
        from_id: &str,
        text: &str,
    ) -> Result<(), String> {
        let agent_id = self
            .resolve_agent(from_id)
            .await
            .ok_or_else(|| format!("子 agent {from_id} 不存在（传 id 或名字）"))?;
        let entry = self
            .sub_agents
            .get(&agent_id)
            .map(|entry| entry.value().clone())
            .ok_or_else(|| format!("子 agent {agent_id} 不存在"))?;
        let runtime = {
            let entry = entry.lock().await;
            entry
                .runtime
                .clone()
                .ok_or_else(|| format!("子 agent {agent_id} 已休眠"))?
        };
        let Some(_lease) = self.work_lease().await else {
            return Err("会话正在关闭，消息未送达".to_string());
        };
        let name = self.agent_label(&agent_id).await;
        self.inbox.notify(
            crate::agent::sessions::notice_bus::Notice::sub_agent_report(
                &agent_id,
                name,
                text.to_string(),
            ),
        );
        runtime.lock().await.mark_sent_to_main();
        Ok(())
    }
}
