//! fork：克隆主 agent 成子 agent，主 agent 让出前台。

use super::lifecycle::run_detached;
use super::*;

impl Session {
    /// fork 当前主 agent 到后台（fork_current 工具）：克隆主 runtime 成子 agent
    /// （保留上下文与权限的运行时状态），主 agent 让出前台（cancel 当前执行回空闲）
    pub async fn fork_current(self: &Arc<Self>) -> Result<String, String> {
        let work_lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能 fork".to_string())?;
        let _pool = self.sub_pool_lock.clone().lock_owned().await;
        let main_runtime = self.runtime();
        let agent_id = format!("sub-{}", uuid::Uuid::new_v4().simple());
        // fork 由界面发起，报错只给人看：不附候选清单
        self.ensure_sub_pool_slot("fork", false).await?;
        // 克隆主 runtime 的上下文，改身份成子 agent（id/parent；恢复侧恒为 Sub）。
        // 工具筛选策略原样继承，子角色排除项由 Step 组装统一应用。
        let main_config = self
            .config_of(&crate::repo::agent_repo::main_agent_key(&self.id))
            .ok_or_else(|| "会话缺少主 agent 配置".to_string())?;
        // 子 agent 的执行端与主分流：自己的事件通道 + 子流 persist
        let sub_tx = self.new_member_stream(&agent_id);
        let runtime = self
            .build_fork_runtime(
                &main_runtime,
                agent_id.clone(),
                main_config.clone(),
                Vec::new(),
                Arc::new(sub_tx.clone()),
            )
            .await
            .runtime()
            .clone();
        let prepared_run = AgentRuntime::prepare_run(
            runtime.clone(),
            self.id.clone(),
            Some(self.sub_done_callback(&agent_id)),
            Some(work_lease),
        )
        .await;

        // fork 同样登记活配置：路由按 id 读得到这一份
        self.configs
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(agent_id.clone(), main_config.clone());

        let session = self.clone();
        run_detached("fork 提交", async move {
            let _pool = _pool;
            let started_at = crate::time::now_iso();
            if let Some(db) = session.deps.db.as_ref() {
                crate::repo::agent_repo::start_sub_agent(
                    db,
                    crate::repo::agent_repo::SubAgentStart {
                        id: &agent_id,
                        origin_session: &session.id,
                        name: "",
                        summary: "fork 自主 agent",
                        config: &main_config,
                        // fork 的上下文继承走 build_fork_runtime（经 context_handle
                        // 转交视图全量拿），登记时没有额外的尾随消息
                        initial_messages: &[],
                        started_at: &started_at,
                    },
                )?;
            }

            // 同 spawn_sub_agent：置 Running、起跑、登记、放行在 commit 里做
            prepared_run
                .commit(|run| {
                    session.sub_agents.insert(
                        agent_id.clone(),
                        Arc::new(Mutex::new(AgentEntry {
                            runtime: Some(runtime.clone()),
                            name: String::new(),
                            summary: "fork 自主 agent".into(),
                            event_tx: sub_tx.clone(),
                            last_active: std::time::Instant::now(),
                            run: Some(run.clone()),
                            transition: None,
                        })),
                    );
                    session.signal_metadata();
                    Ok::<(), String>(())
                })
                .await?;
            main_runtime.lock().await.cancel.cancel();
            Ok(agent_id)
        })
        .await
    }
}
