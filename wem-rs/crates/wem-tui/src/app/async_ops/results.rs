//! 后台结果怎么落回界面：过期结果在此丢弃，合法结果按种类回填。

use wem_protocol::wire::agent::session::SessionSnapshot;

use super::command::{BackendCommand, CommandOutcome, CommandResult};

use crate::app::session;
use crate::app::{App, AppPhase, ChatEntry};

impl App {
    /// 应用后台结果。过期会话或非 latest 结果在这里被静默丢弃。
    pub(crate) fn apply_backend_result(&mut self, result: CommandResult) {
        if !self.async_state.finish(&result) {
            return;
        }
        let changed = match result.outcome {
            CommandOutcome::Aborted(result) => {
                if let Err(e) = result {
                    self.toast = Some((format!("取消失败：{e}"), std::time::Instant::now()));
                }
                true
            }
            CommandOutcome::ChatStarted(result) => {
                match result {
                    Ok(()) => self.run_started = Some(std::time::Instant::now()),
                    Err(e) => {
                        self.main.chat.push_entry(ChatEntry::Error {
                            text: format!("启动对话失败：{e}"),
                        });
                        if self.phase != AppPhase::Cancelling {
                            self.phase = AppPhase::Idle;
                        }
                    }
                }
                true
            }
            CommandOutcome::SubAgentMessageSent {
                agent_id,
                text,
                result,
            } => {
                let view = self.units.views.entry(agent_id.clone()).or_default();
                match result {
                    // 立刻回显：这行字是用户刚打的，排队与否都该看得见
                    Ok(()) => view.chat.push_entry(ChatEntry::UserMessage { text }),
                    Err(e) => view.chat.push_entry(ChatEntry::Error {
                        text: format!("发送给子 agent 失败：{e}"),
                    }),
                }
                true
            }
            CommandOutcome::PermissionResolved {
                approval_id,
                label,
                result,
            } => {
                if self.phase != AppPhase::Cancelling {
                    let current = self
                        .agent
                        .pending_permission
                        .as_ref()
                        .is_some_and(|ctx| ctx.approval_id == approval_id);
                    match result {
                        Ok(()) if current => {
                            self.agent.pending_permission = None;
                            self.main
                                .chat
                                .push_entry(ChatEntry::SystemInfo { text: label });
                        }
                        Err(e) if current => {
                            self.phase = AppPhase::WaitingPermission;
                            self.main.chat.push_entry(ChatEntry::Error {
                                text: format!("审批失败：{e}（请再按一次）"),
                            });
                        }
                        Ok(()) | Err(_) => {}
                    }
                }
                true
            }
            CommandOutcome::QuestionResolved { label, result } => {
                if self.phase != AppPhase::Cancelling {
                    match result {
                        Ok(()) => {
                            self.agent.pending_question = None;
                            self.main
                                .chat
                                .push_entry(ChatEntry::SystemInfo { text: label });
                        }
                        Err(e) => {
                            self.phase = AppPhase::WaitingQuestion;
                            if let Some(q) = self.agent.pending_question.as_mut() {
                                q.submitted = None;
                            }
                            self.main.chat.push_entry(ChatEntry::Error {
                                text: format!("回答失败：{e}（请再按一次）"),
                            });
                        }
                    }
                }
                true
            }
            CommandOutcome::SessionLoaded { session_id, result } => {
                self.apply_loaded_session(session_id, result)
            }
            CommandOutcome::SessionCreated(result) => {
                match result {
                    Ok(session_id) => self.request_resume_session(session_id),
                    Err(e) => {
                        self.agent.pending_prompt = None;
                        self.phase = AppPhase::Idle;
                        self.main.chat.push_entry(ChatEntry::Error {
                            text: format!("创建会话失败：{e}"),
                        });
                    }
                }
                true
            }
            CommandOutcome::SessionDestroyed { session_id, result } => {
                self.apply_destroyed_session(session_id, result)
            }
            CommandOutcome::SessionsListed { folder, result } => {
                let scope_matches = match self.landing_state.scope {
                    crate::app::LandingScope::Folder => folder.is_some(),
                    crate::app::LandingScope::All => folder.is_none(),
                };
                if scope_matches {
                    self.landing_state.sessions = result.unwrap_or_default();
                    self.landing_state.selected = 0;
                    self.landing_state.filter.clear();
                }
                true
            }
            CommandOutcome::ModelsListed(result) => {
                self.apply_model_list(result);
                true
            }
            CommandOutcome::ModelSet {
                agent_id,
                model,
                thinking,
                result,
            } => {
                match result {
                    Ok(()) => {
                        let mut text = match agent_id.as_deref() {
                            // 主 agent：env.model 落成配置写法（同名模型多家声明时
                            // 是全名，退成裸名就分不清换的是哪一家）
                            None => {
                                self.env.model = Some(self.model_reference(&model));
                                format!("✓ 模型已切为 {model}")
                            }
                            // 子 agent：芯片读 roster 推送（内核改完即推），这里
                            // 只负责回执点名目标——不本地猜它的状态
                            Some(id) => format!(
                                "✓ 子 agent {} 的模型已切为 {model}（下一步生效）",
                                self.units.agent_label(id)
                            ),
                        };
                        // 同一次请求设的思考档：回执补一句，写法照 /status 那行
                        //（发之前已按浮层里那一行的支持集算过，会话设的就是这一档）
                        if let Some(level) = thinking {
                            text.push_str(&format!(
                                "，思考档位：{}",
                                crate::app::thinking::level_with_source(
                                    level,
                                    wem_protocol::wire::agent::config::ThinkingSourceView::Session,
                                )
                            ));
                        }
                        self.main.chat.push_entry(ChatEntry::SystemInfo { text });
                    }
                    Err(e) => self.main.chat.push_entry(ChatEntry::Error { text: e }),
                }
                true
            }
            CommandOutcome::DefaultModelSet { model, result } => {
                match result {
                    Ok(()) => self.main.chat.push_entry(ChatEntry::SystemInfo {
                        text: format!("✓ 已设为全局默认模型 → {model}（新会话生效）"),
                    }),
                    Err(e) => self.main.chat.push_entry(ChatEntry::Error { text: e }),
                }
                true
            }
            CommandOutcome::QueueReclaimed(items) => {
                let mut texts = Vec::new();
                let mut failures = Vec::new();
                for (id, result) in items {
                    match result {
                        Ok(text) => {
                            // 服务端确认摘除后才删本地条目：删早了，RPC 失败那一刻
                            // 用户打的那段字就再也找不回来
                            self.agent.queued_inputs.retain(|q| q.id != id);
                            texts.push(text);
                        }
                        Err(e) => failures.push(e),
                    }
                }
                if !texts.is_empty() {
                    self.input.insert_text(&texts.join(
                        "

",
                    ));
                    self.main.chat.push_entry(ChatEntry::SystemInfo {
                        text: format!(
                            "已取回 {} 条排队消息（在输入框，可编辑后重发）",
                            texts.len()
                        ),
                    });
                }
                if !failures.is_empty() {
                    // 失败的条目没删，仍在排队区：提示一次原因，用户可以再按 Alt+↑
                    self.toast = Some((
                        format!("{} 条取回失败：{}（仍在排队）", failures.len(), failures[0]),
                        std::time::Instant::now(),
                    ));
                }
                true
            }
            CommandOutcome::SessionCleared(result) => {
                match result {
                    Ok(()) => {
                        self.history_window.clear();
                        self.main.chat.push_entry(ChatEntry::SystemInfo {
                            text: "已清空对话".into(),
                        });
                    }
                    Err(e) => self.main.chat.push_entry(ChatEntry::Error {
                        text: format!("清空服务端上下文失败：{e}（本地已清，切换会话可对齐）"),
                    }),
                }
                true
            }
            CommandOutcome::HistorySearched { query, result } => {
                match result {
                    Ok(hits) if hits.is_empty() => {
                        self.main.chat.push_entry(ChatEntry::SystemInfo {
                            text: format!("🔍 未找到：{query}"),
                        });
                    }
                    Ok(hits) => {
                        let mut text = format!("🔍 「{query}」命中 {} 条：", hits.len());
                        for (i, hit) in hits.iter().take(10).enumerate() {
                            let one = hit.replace('\n', " ");
                            let cut = one.floor_char_boundary(one.len().min(120));
                            text.push_str(&format!(
                                "
  {}. {}",
                                i + 1,
                                &one[..cut]
                            ));
                        }
                        if hits.len() > 10 {
                            text.push_str(
                                "
  …（只显示前 10 条）",
                            );
                        }
                        self.main.chat.push_entry(ChatEntry::SystemInfo { text });
                        self.main.scroll.auto_follow = true;
                    }
                    Err(e) => self.main.chat.push_entry(ChatEntry::Error {
                        text: format!("检索失败：{e}"),
                    }),
                }
                true
            }
            CommandOutcome::RewindPointsLoaded(result) => {
                match result {
                    Ok(items) => {
                        self.picker.rewind_points = items;
                        self.picker.rewind_points.reverse();
                        if self.picker.rewind_points.is_empty() {
                            self.main.chat.push_entry(ChatEntry::SystemInfo {
                                text: "本会话尚无可回退的对话边界".into(),
                            });
                        } else {
                            self.picker.selected = 0;
                            self.picker.open(crate::app::OverlayKind::Rewind);
                        }
                    }
                    Err(e) => self.main.chat.push_entry(ChatEntry::Error {
                        text: format!("回退点列表拉取失败：{e}"),
                    }),
                }
                true
            }
            CommandOutcome::RewindApplied(result) => {
                match result {
                    Ok(()) => {
                        // 回退只改了服务端的消息记录与工作区文件：客户端必须重新拉
                        // 会话，否则屏幕上还留着已经不存在的消息
                        let session_id = self.agent.session_id.clone();
                        if !session_id.is_empty() {
                            self.async_state.pending_load = Some(session_id.clone());
                            let _ =
                                self.request_backend(BackendCommand::LoadSession { session_id });
                        }
                    }
                    Err(e) => self.main.chat.push_entry(ChatEntry::Error {
                        text: format!("撤销失败：{e}"),
                    }),
                }
                true
            }
            CommandOutcome::StatsLoaded(result) => {
                self.apply_stats_result(result);
                true
            }
            CommandOutcome::PermissionsLoaded(result) => {
                self.apply_permissions_result(result);
                true
            }
            CommandOutcome::CompactionRequested(result) => {
                match result {
                    // 接受只说明压缩已经开始；成功与失败的结果行由事件送达
                    Ok(()) => self.main.chat.push_entry(ChatEntry::SystemInfo {
                        text: "正在压缩上下文（LLM 摘要，可能耗时数十秒）…".into(),
                    }),
                    Err(e) => self.main.chat.push_entry(ChatEntry::Error {
                        text: format!("compact 失败: {e}"),
                    }),
                }
                true
            }
            CommandOutcome::DiffFinished(diff) => {
                match diff {
                    Some(text) => self.main.chat.push_entry(ChatEntry::SystemInfo { text }),
                    None => self.main.chat.push_entry(ChatEntry::SystemInfo {
                        text: "无未提交改动（或非 git 仓库）".into(),
                    }),
                }
                true
            }
            CommandOutcome::AgentConfigLoaded(result) => {
                self.apply_agent_config(result);
                true
            }
            CommandOutcome::McpFailuresLoaded(result) => {
                self.apply_mcp_failures(result);
                true
            }
            CommandOutcome::ConfigSaved {
                write,
                refreshed,
                models,
                switched,
            } => {
                self.apply_saved_config(write, refreshed, models, switched);
                true
            }
            CommandOutcome::ProviderModelsLoaded(result) => {
                self.apply_provider_models(result);
                true
            }
            CommandOutcome::AgentArchiveLoaded { agent_id, result } => {
                self.apply_agent_archive(agent_id, result);
                true
            }
            CommandOutcome::OlderHistoryLoaded(result) => {
                match result {
                    Ok(page) => self.apply_older_history(page),
                    Err(error) => {
                        self.toast = Some((
                            format!("加载更早记录失败: {error}"),
                            std::time::Instant::now(),
                        ));
                        self.needs_redraw = true;
                    }
                }
                true
            }
            CommandOutcome::ContextSnapshotLoaded(result) => {
                match result {
                    Ok(inspection) => {
                        self.context_view.open(inspection);
                    }
                    Err(error) => {
                        let was_open = self.context_view.open;
                        self.context_view.close();
                        if was_open {
                            self.toast = Some((
                                format!("上下文刷新失败：{error}"),
                                std::time::Instant::now(),
                            ));
                        } else {
                            self.main.chat.push_entry(ChatEntry::Error {
                                text: format!("上下文读取失败：{error}"),
                            });
                        }
                    }
                }
                true
            }
            CommandOutcome::TaskOutputLoaded { task_id, result } => {
                self.apply_task_output(task_id, result);
                true
            }
            CommandOutcome::StopFinished { target, result } => {
                self.apply_stop_result(target, result);
                true
            }
        };
        if changed {
            self.needs_redraw = true;
        }
    }

    fn apply_loaded_session(
        &mut self,
        session_id: String,
        content: Result<Box<SessionSnapshot>, crate::daemon_api::SessionLoadError>,
    ) -> bool {
        let content = match content {
            Ok(content) => content,
            Err(crate::daemon_api::SessionLoadError::NotFound) => {
                self.async_state.pending_load = None;
                self.reset_to_landing();
                self.toast = Some((
                    "会话不存在或已被删除，已返回启动页".to_string(),
                    std::time::Instant::now(),
                ));
                return true;
            }
            Err(error @ crate::daemon_api::SessionLoadError::Offline(_)) => {
                // 连接断开会自动重连，当前视图和 session_id 都保留；把瞬时
                // 网络故障写成“会话不存在”会让整个界面进入错误的失效状态。
                self.async_state.pending_load = None;
                self.toast = Some((format!("{error}，正在重连"), std::time::Instant::now()));
                return true;
            }
            Err(crate::daemon_api::SessionLoadError::Failed(error)) => {
                self.async_state.pending_load = None;
                self.main.chat.push_entry(ChatEntry::Error {
                    text: format!("进入会话失败：{error}"),
                });
                self.toast = Some((format!("进入会话失败：{error}"), std::time::Instant::now()));
                self.picker.close();
                return true;
            }
        };
        self.async_state.pending_load = None;
        let history_window =
            session::HistoryWindow::from_page(&session::snapshot_history(&content));
        let entries = history_window.entries();
        let restored_truncated =
            history_window.has_older() || history_window.remote_cursor().is_some();
        // 切会话才清用量。
        // 同会话重订阅（断线恢复 / 事件滞后触发的快照重取）保留本地已显示的 ctx%。
        // 无条件 reset 再回填，快照缺用量时会显示 0%
        let switched = self.agent.session_id != session_id;
        // 切会话 = 上一轮的现场全部作废：流式残余、本轮用时、重试倒计时与取消
        // 态都属于上一个会话，留着就串台——倒计时不到点不走、阶段行的用时从
        // 上一轮算起、取消超时到点又把新会话打回空闲。走同一条收尾，下面
        // set_entries 随即用新快照的历史替换掉整张表。同会话重建（断线恢复 /
        // 事件滞后）不清：快照里没有流式缓冲，清掉就等于把模型正在输出的字抹了
        if switched {
            self.finish_run(None);
        }
        // 切会话时模型以新快照为准：新会话没有模型记录就是 None（走默认模型），
        // 不能留着上一个会话的（header 会显示旧模型，/model default 还会把它
        // 写进全局配置）；同会话重订阅只在快照带了模型时覆盖本地已知值
        if switched {
            self.env.model = (!content.main_agent.config.model.is_empty())
                .then(|| content.main_agent.config.model.clone());
        } else if !content.main_agent.config.model.is_empty() {
            self.env.model = Some(content.main_agent.config.model.clone());
        }
        self.agent.session_id = session_id.clone();
        self.agent.client.set_focus(&session_id);
        // 切会话才重建执行单元：观察目标与子视图是旧会话的东西，留着就是幽灵。
        // 同会话重建（断线恢复 / 事件滞后重取）只换名册——砸掉重建会让正在
        // 观察的子 agent 视图凭空消失、条上选中的单元被踢回主视图
        if switched {
            self.units = crate::app::UnitsState::new();
        }
        self.units.apply_roster(content.roster.clone());
        self.context_view.close();
        // 排队区同理：切会话才清。同会话保留本地列表——条目由
        // InputQueued/InputClaimed 事件维护，而快照的排队条目只有 id / 文本 /
        // 时机，来源与投递档位无从恢复（按快照伪造来源会把机器事件当成用户
        // 输入，Alt+↑ 就会去 RPC 捞它、捞不回来又留在队列里）
        if switched {
            self.agent.queued_inputs.clear();
        }
        self.restore_usage_after_load(switched, content.main_agent.usage);
        self.save_state();
        self.main.chat.set_entries(entries);
        // 空白对话的第一句话：会话已经建好、也订上了，把它发出去
        if let Some(prompt) = self.agent.pending_prompt.take() {
            self.request_main_agent(prompt);
        }
        self.history_window = history_window;
        // 「会话已就位」与「换了会话」是两件事，别混在一起：
        // 落地页必须无条件收起（重启后首次进入时 session_id 没变、
        // switched 为假，若只在 switch 分支收，picker 会一直盖着、
        // Enter 被它吃掉——用户实拍「第一次进去 Enter 被阻塞」）
        let was_landing = self.landing;
        if switched || was_landing {
            self.picker.close();
            self.landing = false;
        }
        // 挂起交互与运行状态以快照为准（阶段校正也在里面，含 run_started）
        self.restore_live_state(&content.main_agent);
        // 同一会话的滞后重建不重置「人在哪儿」：清草稿、拉回首行会让
        // 用户看到「对话中途自己跳了一下」，而模型可能还在跑
        if switched {
            self.input.clear();
            self.main.scroll.offset = 0;
            self.main.scroll.auto_follow = true;
            // 选区是上一个会话视图的状态：不清的话新会话会出现错位高亮、
            // Ctrl+C 还会复制到旧会话的内容
            self.main.scroll.selection.clear();
            self.main.scroll.pending_copy = false;
            self.main.scroll.copied_text = None;
        }
        self.async_state.invalidate_session();
        if restored_truncated {
            self.toast = Some((
                "已显示最近记录；向上滚动继续加载更早历史".into(),
                std::time::Instant::now(),
            ));
        }
        true
    }

    /// 重订阅 / 切会话后的用量恢复。切了会话才清空；快照只在携带真实观测值
    /// 时回填——同会话重订阅把本地 ctx% 冲成 0 是「中断后状态栏归零」的来源
    fn restore_usage_after_load(
        &mut self,
        switched: bool,
        usage: wem_protocol::wire::agent::snapshot::AgentUsageSnapshotView,
    ) {
        if switched {
            self.env.reset_usage();
        }
        if usage.context_max > 0 && usage.context_used > 0 {
            self.env
                .restore_context_usage(usage.context_used, usage.context_max);
        }
    }

    /// 快照重建时对齐「进行中的现场」：挂起交互（待审批 / 待作答）与运行状态。
    ///
    /// 这两样平时只由事件流推进，事件一丢（滞后 / 断线 / TUI 重启）本地就停在
    /// 旧样子：模型在等审批、界面却没有卡片，按键无处可送；或者反过来说「在跑」
    /// 而服务端早就收工了。快照是唯一带得回它们的来源，重建时一律以它为准。
    pub(crate) fn restore_live_state(
        &mut self,
        agent: &wem_protocol::wire::agent::snapshot::AgentSnapshotView,
    ) {
        use wem_protocol::wire::agent::event::AgentRunStateView;

        self.agent.pending_permission = agent.pending_approval.as_ref().map(|pending| {
            crate::app::PendingPermission::with_approval_id(
                pending.approval_id.clone(),
                pending.tool_name.clone(),
                pending.args.clone(),
                pending.message.clone(),
                pending.reason.clone(),
                pending.suggestions.clone(),
            )
        });
        self.agent.pending_question = agent.pending_question.as_ref().map(|pending| {
            crate::app::root::agent_comm::PendingQuestion::from_snapshot(
                pending.questions.clone(),
                pending.auto_resolution_ms,
            )
        });

        // 取消中是用户刚发起的本地状态，快照是取消之前的现场——按它写回会把
        // 界面从「取消中」拉回忙碌态，等 Cancel 收尾的那条路径就永远走不到
        if self.phase == AppPhase::Cancelling {
            return;
        }
        // 挂起交互本身就是「回复被卡住」的真相（modal 也读它们），阶段跟着它们走
        if self.agent.pending_permission.is_some() {
            self.phase = AppPhase::WaitingPermission;
            return;
        }
        if self.agent.pending_question.is_some() {
            self.phase = AppPhase::WaitingQuestion;
            return;
        }
        match agent.run_state {
            // 还在跑：保持忙碌。快照不知道本轮从哪一刻开始，本地已有起点就留着
            Some(AgentRunStateView::Running | AgentRunStateView::WaitingForUser) => {
                self.phase = AppPhase::Thinking;
                self.run_started.get_or_insert_with(std::time::Instant::now);
            }
            // 已收尾：走同一条收尾回空闲并清计时。
            // 流式缓冲里若还剩着半句输出，那就是断线期间结束的那一轮——
            // 收尾把它落成条目，否则它会永远挂在对话底部。
            // 休眠（None）同样属于「没有在跑的一轮」：运行时已释放，照收尾处理
            Some(AgentRunStateView::Idle | AgentRunStateView::Settled) | None => {
                self.finish_run(None);
            }
            Some(AgentRunStateView::Error) => {
                // 历史重建只投影消息，错误原因不在里面：重建时补一条
                // 否则用户看到的是「对话停在一半、什么原因也没说」
                let detail = agent
                    .last_run
                    .as_ref()
                    .and_then(|run| run.error.clone())
                    .unwrap_or_else(|| "本轮以错误结束".to_string());
                self.finish_run(Some(format!("上一轮以错误结束：{detail}")));
            }
        }
        self.needs_redraw = true;
    }

    fn apply_destroyed_session(&mut self, session_id: String, result: Result<(), String>) -> bool {
        if let Err(e) = result {
            self.main.chat.push_entry(ChatEntry::Error {
                text: format!("删除会话失败：{e}"),
            });
            return true;
        }
        self.landing_state
            .sessions
            .retain(|session| session.id != session_id);
        if self.agent.session_id == session_id {
            self.main.chat.push_entry(ChatEntry::SystemInfo {
                text: "当前会话已删除，正在开启新会话…".into(),
            });
            self.request_new_session();
        }
        let n = self.landing_state.filtered_sessions().len();
        if n == 0 {
            self.picker.close();
        } else if self.landing_state.selected >= n {
            self.landing_state.selected = n - 1;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::ObserveTarget;
    use wem_protocol::wire::agent::event::{AgentEvent, AgentRunStateView};
    use wem_protocol::wire::agent::session::RosterStatus;

    /// 会话快照夹具：主 agent 取给定运行状态，名册里有一个子 agent sub1，
    /// 其余字段留空默认（重建只读它用到的那些）
    fn snapshot_fixture(session_id: &str, run_state: AgentRunStateView) -> SessionSnapshot {
        SessionSnapshot {
            session_id: session_id.to_string(),
            folder: None,
            roster: wem_protocol::wire::agent::session::SessionRosterView {
                main_agent: crate::tests::roster_entry(
                    wem_protocol::wire::agent::agent_kind::MAIN_AGENT_ID,
                    RosterStatus::Idle,
                ),
                sub_agents: vec![crate::tests::roster_entry("sub1", RosterStatus::Idle)],
                tasks: Vec::new(),
            },
            queued_inputs: Vec::new(),
            main_agent: wem_protocol::wire::agent::snapshot::AgentSnapshotView {
                session_id: session_id.to_string(),
                agent_id: wem_protocol::wire::agent::agent_kind::MAIN_AGENT_ID.to_string(),
                kind: wem_protocol::wire::agent::agent_kind::AgentKind::Main,
                parent: None,
                name: String::new(),
                summary: String::new(),
                run_state: Some(run_state),
                config: wem_protocol::wire::agent::config::AgentConfigView {
                    model: String::new(),
                    thinking: None,
                    enabled_sources: Vec::new(),
                },
                history: Default::default(),
                stream_epoch: String::new(),
                last_seq: 0,
                resumed_from: None,
                pending_approval: None,
                pending_question: None,
                usage: Default::default(),
                last_run: None,
            },
        }
    }

    /// 重订阅不应把已显示的 ctx% 冲成 0：同会话（断线恢复 / 事件滞后重取）
    /// 保留本地用量；只有切会话才清空。快照缺用量（全 0）时一律不回填
    #[tokio::test]
    async fn resync_keeps_usage_while_session_switch_resets() {
        let mut app = crate::tests::test_app().await;
        app.env.used.total = 50_000;
        app.env.budget_tokens = 200_000;

        // 同会话 + 快照无用量：本地保留（中断后重取快照的路径）
        app.restore_usage_after_load(false, Default::default());
        assert_eq!(app.env.used.total, 50_000);
        assert_eq!(app.env.budget_tokens, 200_000);

        // 同会话 + 快照有新观测：按快照刷新
        app.restore_usage_after_load(
            false,
            wem_protocol::wire::agent::snapshot::AgentUsageSnapshotView {
                context_used: 60_000,
                context_max: 200_000,
                ..Default::default()
            },
        );
        assert_eq!(app.env.used.total, 60_000);

        // 切会话：清空；快照也空 → 显示新会话的空状态
        app.restore_usage_after_load(true, Default::default());
        assert_eq!(app.env.used.total, 0);
    }

    /// 切到没有模型记录的旧会话：env.model 归 None（默认模型），不保留上一个
    /// 会话的模型；同会话重订阅快照缺模型时保留本地已显示的值
    #[tokio::test]
    async fn switching_to_a_session_without_a_model_clears_the_old_model() {
        let mut app = crate::tests::test_app().await;
        assert!(app.env.model.is_some(), "前提：test_app 带着模型");

        let switched = "old-session-without-model";
        app.apply_loaded_session(
            switched.to_string(),
            Ok(Box::new(snapshot_fixture(
                switched,
                AgentRunStateView::Idle,
            ))),
        );
        assert_eq!(
            app.env.model, None,
            "切到无模型旧会话不能留着上一个会话的模型"
        );

        // 同会话重订阅（断线 / 事件滞后）：快照里没写模型，本地已知值不该被抹掉
        app.env.model = Some("known-model".into());
        let same = app.agent.session_id.clone();
        app.apply_loaded_session(
            same.clone(),
            Ok(Box::new(snapshot_fixture(&same, AgentRunStateView::Idle))),
        );
        assert_eq!(app.env.model.as_deref(), Some("known-model"));

        // 切到带模型的会话：以快照为准
        let mut with_model = snapshot_fixture("session-with-model", AgentRunStateView::Idle);
        with_model.main_agent.config.model = "snap-model".into();
        app.apply_loaded_session("session-with-model".into(), Ok(Box::new(with_model)));
        assert_eq!(app.env.model.as_deref(), Some("snap-model"));
    }

    /// 同会话重建（断线恢复 / 事件滞后）保留排队区与执行单元：排队条目和
    /// 观察目标都是本地现场，按「重建 = 换会话」处理会把它们一起抹掉
    #[tokio::test]
    async fn resync_keeps_queue_and_observed_unit() {
        let mut app = crate::tests::test_app().await;
        let session_id = app.agent.session_id.clone();
        app.agent
            .queued_inputs
            .push(crate::tests::queued("q1", "排队中"));
        app.units.set_observe(ObserveTarget::Sub("sub1".into()));
        app.units
            .views
            .get_mut("sub1")
            .expect("set_observe 已把视图建好")
            .chat
            .push_entry(ChatEntry::SystemInfo {
                text: "子视图内容".into(),
            });

        app.apply_loaded_session(
            session_id.clone(),
            Ok(Box::new(snapshot_fixture(
                &session_id,
                AgentRunStateView::Idle,
            ))),
        );
        assert_eq!(app.agent.queued_inputs.len(), 1, "同会话重建保留排队区");
        assert_eq!(
            app.units.observe,
            ObserveTarget::Sub("sub1".into()),
            "观察目标留在原处"
        );
        assert!(
            app.units
                .views
                .get("sub1")
                .is_some_and(|view| !view.chat.entries.is_empty()),
            "观察视图的内容不因重建而消失"
        );

        // 切会话：旧会话的排队条目与观察目标都不属于新会话
        let other = "other-session";
        app.apply_loaded_session(
            other.to_string(),
            Ok(Box::new(snapshot_fixture(other, AgentRunStateView::Idle))),
        );
        assert!(app.agent.queued_inputs.is_empty(), "切会话清空排队区");
        assert_eq!(app.units.observe, ObserveTarget::Main, "切会话回主视图");
    }

    /// 切会话 = 上一轮的现场全部作废：重试倒计时、本轮用时、流式残余（缓冲与
    /// 匀速泵里还没显形的字）与取消态都属于上一个会话。留着就往新会话串台——
    /// 倒计时不到点不走、用时从上一轮算起、取消超时到点把新会话打回空闲
    #[tokio::test]
    async fn switching_sessions_discards_the_previous_runs_live_state() {
        let mut app = crate::tests::test_app().await;
        app.phase = AppPhase::Cancelling;
        app.agent.cancel_started = Some(std::time::Instant::now());
        app.retry = Some(crate::app::RetryWait {
            attempt: 2,
            max_attempts: 5,
            since: std::time::Instant::now(),
            delay: std::time::Duration::from_secs(4),
            reason: "API error (status 503)".into(),
        });
        app.main.chat.streaming_text = "上一轮的半句".into();
        app.main.chat.apply_event(&AgentEvent::TextDelta {
            text: "还在泵里".into(),
        });

        let other = "other-session";
        app.apply_loaded_session(
            other.to_string(),
            Ok(Box::new(snapshot_fixture(other, AgentRunStateView::Idle))),
        );

        assert_eq!(
            app.phase,
            AppPhase::Idle,
            "阶段按新会话的快照走，不留在上一轮的取消中"
        );
        assert!(app.agent.cancel_started.is_none(), "取消态属于上一轮");
        assert!(app.retry.is_none(), "重试倒计时属于上一轮");
        assert!(app.run_started.is_none(), "本轮用时属于上一轮");
        assert!(
            !app.main.chat.has_content(),
            "上一轮的流式残余不落进新会话的对话: {:?}",
            app.main.chat.entries
        );
    }

    /// 新会话自己还在跑时，本轮用时从切进来这一刻起算——上一轮的起点已经作废，
    /// 接着它算就是「刚进来就显示跑了十分钟」
    #[tokio::test]
    async fn switching_into_a_running_session_restarts_the_run_clock() {
        let mut app = crate::tests::test_app().await;
        app.run_started = Some(std::time::Instant::now() - std::time::Duration::from_secs(30));

        let other = "other-session";
        let before = std::time::Instant::now();
        app.apply_loaded_session(
            other.to_string(),
            Ok(Box::new(snapshot_fixture(
                other,
                AgentRunStateView::Running,
            ))),
        );

        assert_eq!(app.phase, AppPhase::Thinking, "快照说新会话还在跑");
        let started = app.run_started.expect("在跑就有本轮起点");
        assert!(
            started >= before,
            "用时从切进来的这一刻算，不接上一轮的起点: {started:?}"
        );
    }

    /// 快照重建补齐挂起交互并校正阶段：待审批的事件丢了本地就没有卡片、按键
    /// 无处可送；已收尾的轮次也不该继续显示「在跑」或留着上一轮的起点
    #[tokio::test]
    async fn rebuild_restores_pending_interaction_and_phase() {
        let mut app = crate::tests::test_app().await;
        let session_id = app.agent.session_id.clone();

        let mut waiting = snapshot_fixture(&session_id, AgentRunStateView::WaitingForUser);
        waiting.main_agent.pending_approval = Some(
            wem_protocol::wire::agent::pending::PendingApprovalSnapshot {
                approval_id: "ap1".into(),
                tool_name: "shell".into(),
                args: serde_json::json!({ "command": "rm -rf build" }),
                message: "要执行命令".into(),
                reason: wem_protocol::wire::agent::permission::DecisionReasonView::Default,
                suggestions: Vec::new(),
            },
        );
        app.apply_loaded_session(session_id.clone(), Ok(Box::new(waiting)));
        assert!(
            app.agent
                .pending_permission
                .as_ref()
                .is_some_and(|ctx| ctx.approval_id == "ap1"),
            "待审批从快照重建（面板的判据就是它）"
        );
        assert_eq!(app.phase, AppPhase::WaitingPermission, "阶段跟着挂起交互走");

        // 已收尾且快照里没有挂起交互：回到空闲，清掉卡片与本轮起点
        app.run_started = Some(std::time::Instant::now());
        app.apply_loaded_session(
            session_id.clone(),
            Ok(Box::new(snapshot_fixture(
                &session_id,
                AgentRunStateView::Settled,
            ))),
        );
        assert!(
            app.agent.pending_permission.is_none(),
            "快照里没有的挂起交互要清掉"
        );
        assert_eq!(app.phase, AppPhase::Idle);
        assert!(app.run_started.is_none(), "收尾后清本轮起点");
    }

    #[tokio::test]
    async fn offline_session_load_keeps_the_current_view() {
        let mut app = crate::tests::test_app().await;
        let session_id = app.agent.session_id.clone();

        app.apply_loaded_session(
            session_id.clone(),
            Err(crate::daemon_api::SessionLoadError::Offline(
                "连接已断开".into(),
            )),
        );

        assert_eq!(app.agent.session_id, session_id, "断线不销毁当前会话身份");
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|(text, _)| text.contains("正在重连") && !text.contains("会话不存在"))
        );
    }

    #[tokio::test]
    async fn missing_session_returns_to_landing() {
        let mut app = crate::tests::test_app().await;

        app.apply_loaded_session(
            app.agent.session_id.clone(),
            Err(crate::daemon_api::SessionLoadError::NotFound),
        );

        assert!(app.agent.session_id.is_empty(), "失效会话身份必须清掉");
        assert!(app.landing, "会话不存在时应回到启动页");
    }

    /// 回退成功后必须重新拉会话：服务端消息记录与工作区文件都变了，客户端留着
    /// 旧消息就是「按了回退没反应」
    #[tokio::test]
    async fn rewind_success_reloads_the_session() {
        let mut app = crate::tests::test_app().await;
        let session_id = app.agent.session_id.clone();

        // 造一条与 enqueue 配对的结果，才能通过 AsyncState::finish 的代次校验
        assert!(app.async_state.enqueue(BackendCommand::Rewind {
            session_id: session_id.clone(),
            point_id: "p1".into(),
        }));
        let envelope = app.async_state.outbox.pop().expect("rewind 已入队");
        let result = CommandResult {
            request_id: envelope.request_id,
            session_generation: envelope.session_generation,
            key: envelope.key,
            outcome: CommandOutcome::RewindApplied(Ok(())),
        };
        app.drain_backend_commands();
        app.apply_backend_result(result);

        let commands = app.drain_backend_commands();
        assert!(
            commands
                .iter()
                .any(|c| matches!(c.command, BackendCommand::LoadSession { .. })),
            "回退成功后要重新加载会话"
        );
        assert_eq!(
            app.async_state.pending_load.as_deref(),
            Some(session_id.as_str()),
            "加载结果按最后点开的会话归属"
        );
    }

    /// 造一条与 enqueue 配对的 compact 信封，才能通过 AsyncState::finish 的代次校验
    fn compact_envelope(app: &mut App) -> super::super::command::CommandEnvelope {
        let session_id = app.agent.session_id.clone();
        assert!(
            app.async_state
                .enqueue(BackendCommand::Compact { session_id })
        );
        app.async_state.outbox.pop().expect("compact 已入队")
    }

    /// 压缩被拒绝：原因直接给出来，之前不该先推「正在压缩」
    #[tokio::test]
    async fn compact_refusal_shows_the_reason_without_a_compressing_line() {
        let mut app = crate::tests::test_app().await;
        let envelope = compact_envelope(&mut app);

        app.apply_backend_result(CommandResult {
            request_id: envelope.request_id,
            session_generation: envelope.session_generation,
            key: envelope.key,
            outcome: CommandOutcome::CompactionRequested(Err(
                "会话正在运行或压缩中，或还有排队输入；空闲后再压缩".into(),
            )),
        });

        assert!(
            app.main.chat.entries.iter().any(|e| matches!(
                e,
                ChatEntry::Error { text } if text.starts_with("compact 失败: 会话正在运行或压缩中")
            )),
            "拒绝原因应展示"
        );
        assert!(
            !app.main.chat.entries.iter().any(|e| matches!(
                e,
                ChatEntry::SystemInfo { text } if text.contains("正在压缩")
            )),
            "被拒绝的请求不该留下「正在压缩」"
        );
    }

    /// 压缩被接受：RPC 结果只推「正在压缩」，成功那一行不在这里出
    #[tokio::test]
    async fn accepted_compaction_only_announces_that_it_started() {
        let mut app = crate::tests::test_app().await;
        let envelope = compact_envelope(&mut app);

        app.apply_backend_result(CommandResult {
            request_id: envelope.request_id,
            session_generation: envelope.session_generation,
            key: envelope.key,
            outcome: CommandOutcome::CompactionRequested(Ok(())),
        });

        assert!(
            app.main.chat.entries.iter().any(
                |e| matches!(e, ChatEntry::SystemInfo { text } if text.contains("正在压缩上下文"))
            ),
            "接受后才推「正在压缩」"
        );
        assert!(
            !app.main.chat.entries.iter().any(|e| matches!(
                e,
                ChatEntry::SystemInfo { text } if text.contains("上下文已压缩")
            )),
            "成功行由 SystemNotice 事件带来，不由 RPC 结果出"
        );
    }
}
