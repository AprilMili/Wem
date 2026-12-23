//! 对话事实：清空、回退（编辑快照 / 对话）、手动压缩、历史
//!
//! 变化的理由：用户怎么整理自己的对话——清空、退回某个点、压缩、翻历史。
//! 这里每一处都同时动持久事实（消息流事件）与内存窗口，两者必须成对。

use crate::agent::events::AgentUpdate;
use crate::agent::message::AgentMessage;

use crate::repo::session_repo::{RewindPoint, RewindPointKind};

use crate::agent::storage::HistoryWrite;

use crate::agent::runtime::AgentRuntime;

use super::state::Session;

impl Session {
    /// 检索客户端当前时间线；压缩边界保留，清空与回退已经应用。
    pub fn search_history(&self, query: &str, limit: usize) -> Vec<String> {
        self.agent_message_log()
            .search_timeline(query, limit)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|message| message.text_content().map(str::to_string))
            .collect()
    }

    /// 列出本会话的编辑快照点（/rewind 的列表数据源；按时间倒序）
    pub fn list_snapshots(&self) -> Vec<(String, crate::agent::storage::SnapshotManifest)> {
        self.snapshots.list_points()
    }

    // ─── 回退点（编辑快照 + 对话回退）───────────

    /// 当前可用的统一回退点：先从有效对话派生安全边界，再把该轮编辑快照
    /// 绑定到最近的用户消息边界。快照时间晚于用户消息、早于下一次用户输入，
    /// 因此恢复语义是“保留这次请求，撤掉这轮执行过程与文件改动”。
    fn bound_rewind_candidates(
        &self,
    ) -> Result<Vec<crate::repo::session_repo::RewindCandidate>, String> {
        let mut candidates = self.agent_message_log().rewind_candidates()?;
        let mut snapshots = self.list_snapshots();
        snapshots.reverse();
        for (point_id, manifest) in snapshots {
            let Some(target) = candidates
                .iter_mut()
                .filter(|point| {
                    point.point.kind == RewindPointKind::UserMessage
                        && point.point.created_at <= manifest.created_at
                })
                .max_by_key(|point| point.target_seq)
            else {
                continue;
            };
            target.point.snapshot_point = Some(point_id);
            target.point.files = manifest.files.into_iter().map(|entry| entry.path).collect();
        }
        Ok(candidates)
    }

    /// 回退点是历史投影；读不出来就是读不出来，不能拿空列表冒充「没有回退点」。
    pub fn list_rewind_points(&self) -> Result<Vec<RewindPoint>, String> {
        Ok(self
            .bound_rewind_candidates()?
            .into_iter()
            .map(|candidate| candidate.point)
            .collect())
    }

    fn rewind_candidate(
        &self,
        point_id: &str,
    ) -> Result<Option<crate::repo::session_repo::RewindCandidate>, String> {
        let candidates = self.bound_rewind_candidates()?;
        Ok(candidates
            .into_iter()
            .find(|candidate| candidate.point.id == point_id))
    }

    /// 对话回退（rewind）：把有效历史截回 target_seq（含），之后可以继续聊。
    /// 只追加一条 Rewound 事件，不物理删除任何行——旧消息仍在盘上，派生时被
    /// 折叠掉。回退前校验：会话空闲、目标落在已有事件之前、截断点不拆散工具配对。
    pub async fn rewind_conversation(&self, point_id: &str, reason: &str) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能回退对话".to_string())?;
        // 全程持有主运行锁：从空闲检查到内存窗口重建之间不允许新 Run 插进来。
        // 回退会改变“哪些事实属于当前世界”，与执行现场交错会出现旧任务写新视图。
        let runtime = self.runtime();
        let mut rt = runtime.lock().await;
        if rt.is_busy() {
            return Err(format!(
                "会话正在运行（{:?}），先等这轮结束再回退",
                rt.state()
            ));
        }
        if !rt.inbox.is_empty() {
            return Err("还有排队中的输入，先处理或撤回再回退".to_string());
        }
        if rt.pending_interaction.is_pending() {
            return Err("还有待处理的审批或提问，先处理再回退".to_string());
        }
        if self
            .tasks
            .list()
            .iter()
            .any(|task| !task.status.is_terminal())
        {
            return Err("还有正在运行的后台任务，先终止或等它结束再回退".to_string());
        }
        if !self.sub_agents.is_empty() {
            return Err("还有未释放子 agent，先释放后再回退".to_string());
        }

        let history = self.agent_message_log();
        let candidate = self
            .rewind_candidate(point_id)?
            .ok_or_else(|| format!("回退点不存在或已失效：{point_id}"))?;
        let target_seq = candidate.target_seq;
        let snapshot_point = candidate.point.snapshot_point;
        let max = history
            .max_seq()?
            .ok_or_else(|| "会话还没有可回退的事件".to_string())?;
        if target_seq < 0 || target_seq > max {
            return Err(format!(
                "回退点必须是已有事件（当前最大序号 {max}，目标 {target_seq}）"
            ));
        }
        if !history.rewind_target_visible(target_seq)? {
            return Err("回退点不在当前对话里，不能复活已被回退的内容".to_string());
        }

        // 截断后的模型视角要先检查工具配对：拆散 tool_use↔tool_result 会让
        // Anthropic/DeepSeek 端点 400
        let projected = history.effective_messages_up_to(target_seq)?;
        if !crate::repo::session_repo::tool_pairs_complete(&projected) {
            return Err(
                "回退点落在一次工具调用的中间，会拆散工具调用与结果；换到本轮开始前".to_string(),
            );
        }

        let store = self.snapshots.clone();
        let restore = match snapshot_point.as_ref() {
            Some(point) => {
                let (intent, restored) = store.begin_restore(point, target_seq, max)?;
                Some((intent, restored))
            }
            None => None,
        };
        let restored_files = restore.as_ref().map_or(0, |(_, count)| *count);

        // 模型也需要知道用户放弃了后续走向；这条消息随 Rewound 之后进入
        // 新的有效视图，不包含被回退掉的未来内容。
        let notice = AgentMessage::notice(if restored_files == 0 {
            "对话已回退到指定位置，后续内容不再作为上下文。".to_string()
        } else {
            format!(
                "对话已回退到指定位置，并恢复 {restored_files} 个文件；后续内容不再作为上下文。"
            )
        });

        if let Err(error) = history.write(&HistoryWrite::Rewind {
            target_seq,
            snapshot_point,
            reason: reason.to_string(),
            notice,
        }) {
            if let Some((intent, _)) = restore {
                if let Err(rollback_error) = store.rollback_restore_intent(&intent) {
                    tracing::error!(session = %self.id, %rollback_error, "回退失败后恢复文件失败");
                } else {
                    store.finish_restore(&intent);
                }
            }
            return Err(error);
        }
        if let Some((intent, _)) = restore {
            store.finish_restore(&intent);
        }

        // 内存窗口同步：清空计量 / 压缩状态后填入回退后的有效视图
        let new_view = history.effective_messages()?;
        rt.context_manager.clear().await;
        rt.context_manager.replace_all(new_view).await;
        // 账变了：发一条信号，占用由订阅方查报告
        rt.announce_context_changed();

        let _ = self.main_agent.event_tx.send(AgentUpdate::SystemNotice {
            text: if restored_files == 0 {
                "已回退对话，被回退的内容不再进入后续上下文".to_string()
            } else {
                format!("已回退对话，并恢复 {restored_files} 个文件")
            },
        });
        Ok(())
    }

    // ─── 压缩与清空 ─────────────────────────────

    /// 手动触发压缩（/compact 命令用）。走与自动压缩同一条 compact 管线。
    /// 与执行互斥：自动压缩在执行间隙执行，手动压缩必须避开进行中的
    /// 执行——检查与占位在同一把 runtime 锁内完成（start_chat 的检查+置
    /// Running 也在锁内），压缩期间新执行被 SessionBusy 拒绝
    /// 答复只表示接受或拒绝：摘要交给 spawn 出去的任务，结果经事件流送达
    /// （成功 SystemNotice，失败 Error）。RPC 处理函数在连接的读循环上顺序执行，
    /// 在这里等模型会把这条连接后面的请求全部堵住；客户端断开还会取消这条
    /// future，压缩做到一半停下、结果无人知晓
    pub async fn force_compact(&self) -> Result<(), String> {
        let lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能压缩".to_string())?;

        // 拒绝性的检查都放在占运行位之前：被拒绝的请求不碰运行态。
        // 压缩模型配了就用快照里造好的接口（与后台压缩同一路由），没配沿用
        // 会话当前模型
        let settings = self
            .settings_of(&crate::repo::agent_repo::main_agent_key(&self.id))
            .ok_or_else(|| "会话缺少主 agent 设置".to_string())?;
        let current = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        let provider = match current.compaction_api.clone() {
            Some(api) => api,
            None => {
                current
                    .catalog
                    .resolve_turn(
                        &settings.model,
                        settings.temperature,
                        settings.thinking,
                        None,
                    )?
                    .api
            }
        };

        let runtime = self.runtime();
        // 占住运行位（不发事件）：压缩期间 start_chat 因 Running 拒绝新执行。
        // 占位由 RAII 收尾，spawn 出去的任务在压缩里 panic 也不会把会话永久留在 Running
        let occupancy = AgentRuntime::occupy(&runtime).await?;
        let cm = runtime.lock().await.context_handle();
        let event_tx = self.main_agent.event_tx.clone();
        tokio::spawn(async move {
            // 租约随任务活着：压缩做完之前会话不会被冷卸载或销毁
            let _lease = lease;
            let result = cm
                .compact(
                    wem_agent_core::agent::runtime::CompactMode::Immediate,
                    provider,
                )
                .await;
            // 正常路径同步复位，调用方紧接着就能起新一轮
            occupancy.release().await;
            match result {
                Ok(_) => {
                    runtime.lock().await.announce_context_changed();
                    event_tx.send(AgentUpdate::SystemNotice {
                        text: "上下文已压缩：旧对话收进摘要，窗口已释放".to_string(),
                    });
                }
                Err(reason) => {
                    event_tx.send(AgentUpdate::Error {
                        message: format!("压缩未完成：{reason}（上下文与记录未改动）"),
                    });
                }
            }
        });
        Ok(())
    }

    /// 清空对话（/clear）：先往流里写清空边界（持久事实），再清内存上下文。
    /// 只清内存会让「界面空了、恢复后又全回来」；只写事件不清内存则这一轮请求
    /// 还带着旧历史，清空后第一条消息仍撞同一个 400
    pub async fn clear_conversation(&self) -> Result<(), String> {
        let _lease = self
            .work_lease()
            .await
            .ok_or_else(|| "会话正在关闭，不能清空".to_string())?;
        let runtime = self.runtime();
        {
            let rt = runtime.lock().await;
            if rt.is_busy() || !rt.inbox.is_empty() {
                return Err("会话空闲且没有排队输入后才能清空".to_string());
            }
            let cm = rt.context_manager.clone();
            // 先放 runtime 锁再锁 cm：两把锁嵌套会在压缩占着 cm 时把
            // start_chat / 通知注入一起拖住
            drop(rt);
            self.agent_message_log().write(&HistoryWrite::Clear)?;
            cm.clear().await;
            runtime.lock().await.announce_context_changed();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::agent::config::AgentRecord;

    use crate::agent::catalog::snapshot::CatalogSnapshot;
    use crate::agent::sessions::registry::SessionRegistry;
    use crate::agent::sessions::settings::SessionSettings;

    #[tokio::test]
    async fn rewind_point_binds_snapshot_and_restores_conversation()
    -> Result<(), Box<dyn std::error::Error>> {
        // 回退点存成快照，落在数据根下：数据根给一份独占的临时目录
        let data_root = tempfile::tempdir().unwrap();
        let mgr = SessionRegistry::with_db(
            crate::repo::init_memory_db(),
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
        let history = session.agent_message_log();

        history.append(&crate::agent::message::AgentMessage::user("帮我改文件"))?;
        history.append(&crate::agent::message::AgentMessage::assistant("已经改完"))?;

        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let file = dir.path().join("a.txt");
        std::fs::write(&file, "original").unwrap();

        let store = session.snapshots.clone();
        let point = store.open_point().unwrap();
        store.save_file(&point, &file);
        std::fs::write(&file, "changed").unwrap();

        let points = session.list_rewind_points().unwrap();
        let target = points
            .iter()
            .find(|point| point.snapshot_point.is_some())
            .expect("快照应绑定到用户消息边界");
        assert_eq!(target.files, vec![file.to_string_lossy().to_string()]);

        session
            .rewind_conversation(&target.id, "test rewind")
            .await
            .unwrap();

        assert_eq!(std::fs::read_to_string(&file).unwrap(), "original");
        let effective = history.effective_messages()?;
        let texts: Vec<&str> = effective.iter().filter_map(|m| m.text_content()).collect();
        assert!(
            texts.iter().any(|text| text.contains("帮我改文件")),
            "目标边界前的用户消息应保留"
        );
        assert!(
            !texts.iter().any(|text| text.contains("已经改完")),
            "目标边界后的助手消息应被遮蔽"
        );

        // 第一次恢复前保存的是 changed；再次选择同一边界应把这份“回退前状态”
        // 拿回来，用户可以反向撤销。
        session
            .rewind_conversation(&target.id, "undo rewind")
            .await
            .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed");

        Ok(())
    }

    #[tokio::test]
    async fn rewind_rejects_running_conversation() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        let runtime = mgr.get_session(&id).unwrap().runtime();
        runtime
            .lock()
            .await
            .set_state(crate::agent::runtime::AgentRunState::Running);

        let session = mgr.get_session(&id).unwrap();
        let err = session
            .rewind_conversation("seq-0", "too busy")
            .await
            .expect_err("运行中不允许回退");
        assert!(err.contains("正在运行"), "错误应说明会话仍在运行：{err}");
    }
}
