//! 浮层按键分发：picker（help / model / config / history / rewind）、上下文页、
//! 审批卡。导航 / 过滤 / 退格共用 overlay::list_nav_key。

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use wem_protocol::wire::agent::permission::ApprovalDecisionView;

use crate::app::{App, AppPhase, OverlayKind};

/// 审批卡的防误触窗口：卡片弹出后这段时间内的按键不作数（打字途中的回车
/// 不能算「用户已允许」）。Claude Code 用 200ms，理由同：人的按键间隔 50-150ms
const APPROVAL_GRACE: std::time::Duration = std::time::Duration::from_millis(200);

impl App {
    /// 浮层按键路由（kind 决定行为）
    pub(super) fn handle_picker_key(&mut self, key: KeyEvent) {
        match self.picker.kind {
            OverlayKind::Model => self.handle_model_picker_key(key),
            OverlayKind::Help => {
                if matches!(
                    key.code,
                    KeyCode::Esc | KeyCode::Enter | KeyCode::Char('?') | KeyCode::Char('q')
                ) {
                    self.picker.close();
                }
            }
            OverlayKind::Config => self.handle_config_key(key),
            OverlayKind::History => self.handle_history_picker_key(key),
            OverlayKind::Rewind => self.handle_rewind_key(key),
        }
    }

    pub(super) fn handle_context_key(&mut self, key: KeyEvent) {
        // 清空确认态下按其它任何键都先取消（Esc 关页本身也退出确认）
        if self.context_view.confirm_clear && !matches!(key.code, KeyCode::Char('x') | KeyCode::Esc)
        {
            self.context_view.confirm_clear = false;
        }
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.context_view.close(),
            KeyCode::Tab | KeyCode::Right => self.context_view.next_section(),
            KeyCode::BackTab | KeyCode::Left => self.context_view.prev_section(),
            KeyCode::Char('1') => self
                .context_view
                .set_section(crate::app::ContextSection::Environment),
            KeyCode::Char('2') => self
                .context_view
                .set_section(crate::app::ContextSection::Messages),
            KeyCode::Up | KeyCode::Char('k') => self.context_view.scroll_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.context_view.scroll_by(1),
            KeyCode::PageUp => self
                .context_view
                .scroll_by(-(self.context_view.page_rows() as isize)),
            KeyCode::PageDown => self
                .context_view
                .scroll_by(self.context_view.page_rows() as isize),
            KeyCode::Home => self.context_view.scroll_to_top(),
            KeyCode::End => self.context_view.scroll_to_end(),
            KeyCode::Char('r') => self.request_context(),
            // 管理动作：压缩就地异步（稍后 r 刷新）；回退/清空会改写内容，关页回聊天执行
            KeyCode::Char('c') => {
                self.request_compact();
                self.toast = Some(("已请求压缩，完成后按 r 刷新查看".into(), Instant::now()));
            }
            KeyCode::Char('b') => {
                self.context_view.close();
                self.request_rewind_picker();
            }
            KeyCode::Char('x') => {
                if self.context_view.confirm_clear {
                    self.context_view.close();
                    self.request_clear_session();
                } else {
                    self.context_view.confirm_clear = true;
                }
            }
            _ => {}
        }
        self.needs_redraw = true;
    }

    /// /rewind 回退点列表：导航 + Enter 立即提交回退命令。
    /// 无过滤词，导航走公共实现
    fn handle_rewind_key(&mut self, key: KeyEvent) {
        let len = self.picker_list_len().unwrap_or(0);
        if crate::app::overlay::list_nav_key(key, &mut self.picker.selected, len, None, &[]) {
            return;
        }
        match key.code {
            KeyCode::Enter => {
                let point_id = self
                    .picker
                    .rewind_points
                    .get(self.picker.selected)
                    .map(|item| item.id.clone());
                if let Some(point_id) = point_id {
                    self.request_rewind(point_id);
                }
                self.picker.close();
            }
            KeyCode::Esc => self.picker.close(),
            _ => {}
        }
    }

    /// Ctrl+R 打开历史搜索（仅空闲且有历史时；回复进行中忽略，避免打断流式）
    pub(super) fn open_history_search(&mut self) {
        if self.phase != AppPhase::Idle || self.input.history.is_empty() {
            return;
        }
        self.picker.history_filter.clear();
        self.picker.selected = 0;
        self.picker.open(OverlayKind::History);
    }

    /// 历史搜索浮层：过滤输入 + 导航 + Enter 填入输入框。
    /// 导航 / 过滤 / 退格走公共实现（overlay::list_nav_key）
    fn handle_history_picker_key(&mut self, key: KeyEvent) {
        let len = self.picker_list_len().unwrap_or(0);
        if crate::app::overlay::list_nav_key(
            key,
            &mut self.picker.selected,
            len,
            Some(&mut self.picker.history_filter),
            &[],
        ) {
            return;
        }
        match key.code {
            KeyCode::Enter => {
                if let Some(idx) = self
                    .picker
                    .filtered_history(&self.input.history)
                    .get(self.picker.selected)
                    .copied()
                    && let Some(text) = self.input.history.get(idx)
                {
                    self.input.text = text.clone();
                    self.input.cursor = self.input.text.len();
                    self.input.history_index = 0;
                    self.picker.close();
                }
            }
            KeyCode::Esc => self.picker.close(),
            _ => {}
        }
    }

    /// Model 浮层：导航 + 切模型（Enter 一次提交模型与待生效的思考档）。
    ///
    /// ↑↓/jk 换行时待生效的思考档作废——那是给上一行挑的档；←/→ 在高亮模型能
    /// 选的档里循环待生效档（会话层，子 agent 视图不动）。无过滤词（模型列表
    /// 不接受过滤输入），导航走公共实现
    fn handle_model_picker_key(&mut self, key: KeyEvent) {
        let len = self.picker_list_len().unwrap_or(0);
        let before = self.picker.selected;
        if crate::app::overlay::list_nav_key(key, &mut self.picker.selected, len, None, &[]) {
            if self.picker.selected != before {
                self.picker.pending_thinking = None;
            }
            return;
        }
        match key.code {
            KeyCode::Left => self.cycle_picker_thinking(-1),
            KeyCode::Right => self.cycle_picker_thinking(1),
            KeyCode::Enter => {
                let picked = self.agent.models.get(self.picker.selected).cloned();
                if let Some(entry) = picked {
                    // 动过档位才带 thinking；没动过 = 不改会话档。子 agent 视图
                    // 一定不带：daemon 不接受 agent_id 与 thinking 同现
                    let thinking = self
                        .picker
                        .pending_thinking
                        .filter(|_| self.picker_thinking_editable());
                    self.request_session_model(entry.model, thinking);
                    self.picker.close();
                }
            }
            KeyCode::Esc => self.picker.close(),
            _ => {}
        }
    }

    pub(super) fn handle_approval_key(&mut self, key: KeyEvent) {
        // 防误触窗口：卡片刚弹出的一小段时间忽略按键——用户打字途中的回车
        // 若与弹卡同帧到达，会被当成「允许高危操作」。人的按键间隔 50-150ms
        if let Some(ctx) = self.agent.pending_permission.as_ref()
            && ctx.shown_at.elapsed() < APPROVAL_GRACE
        {
            return;
        }
        // Ctrl+O：展开/收起完整参数（安全审查要能看全待批的命令原文）
        if key.code == KeyCode::Char('o') && key.modifiers.contains(KeyModifiers::CONTROL) {
            if let Some(ctx) = self.agent.pending_permission.as_mut() {
                ctx.expanded = !ctx.expanded;
            }
            self.needs_redraw = true;
            return;
        }
        match key.code {
            KeyCode::Char('y') | KeyCode::Enter => {
                self.request_permission(ApprovalDecisionView::AllowOnce);
            }
            KeyCode::Char('a') => {
                // 没有可固化的规则时 a 键不动作：卡片本身就不显示这个键
                //（ui/overlay/approval.rs 按 has_always 过滤），静默降级成「允许一次」
                // 等于让用户按了个不存在的键却批准了高危操作
                let Some(rule) = self
                    .agent
                    .pending_permission
                    .as_ref()
                    .and_then(|c| c.suggested_rule())
                else {
                    self.toast = Some((
                        "该工具没有可固化的规则：按 y 允许一次".into(),
                        Instant::now(),
                    ));
                    self.needs_redraw = true;
                    return;
                };
                self.request_permission(ApprovalDecisionView::AllowAlways { rule });
            }
            // d：拒绝并始终（同一建议规则值，方向为 deny）
            KeyCode::Char('d') => {
                let Some(rule) = self
                    .agent
                    .pending_permission
                    .as_ref()
                    .and_then(|c| c.suggested_rule())
                else {
                    self.toast = Some((
                        "该工具没有可固化的规则：按 n 拒绝一次".into(),
                        Instant::now(),
                    ));
                    self.needs_redraw = true;
                    return;
                };
                self.request_permission(ApprovalDecisionView::DenyAlways { rule });
            }
            KeyCode::Char('n') | KeyCode::Esc => {
                self.request_permission(ApprovalDecisionView::Deny);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use crossterm::event::KeyCode;

    use crate::app::Modal;
    use crate::tests::{ctrl, key, test_app};

    fn context_snapshot() -> wem_protocol::wire::agent::context::ContextSnapshot {
        wem_protocol::wire::agent::context::ContextSnapshot {
            session_id: "session-1".into(),
            agent_id: "main".into(),
            model: "test".into(),
            step: None,
            generation: 0,
            entries: vec![
                wem_protocol::wire::agent::context::ContextEntryView::System("system".into()),
                wem_protocol::wire::agent::context::ContextEntryView::Message(
                    wem_protocol::wire::agent::message::MessageView::user("问题"),
                ),
            ],
            stats: wem_protocol::wire::agent::context::ContextEntryStatsView {
                environment_count: 1,
                message_count: 1,
                message_by_kind: vec![(
                    wem_protocol::wire::agent::message::MessageKind::new(
                        wem_protocol::wire::agent::message::MessageKind::CONVERSATION,
                    ),
                    1,
                )],
            },
            used: wem_protocol::wire::agent::context::ContextUsedView {
                system: 2,
                messages: 8,
                total: 10,
                ..Default::default()
            },
            budget_tokens: 100,
            compact: wem_protocol::wire::agent::context::CompactStatus::Idle,
            recent_usage: Vec::new(),
            segments: Vec::new(),
            history: wem_protocol::wire::agent::context::CompactionHistoryView::default(),
            warnings: Vec::new(),
        }
    }

    #[tokio::test]
    async fn context_page_closes_with_escape() {
        let mut app = test_app().await;
        app.context_view.open(context_snapshot());
        assert_eq!(app.modal(), Some(Modal::Context));

        app.handle_key(key(KeyCode::Esc));

        assert!(!app.context_view.open);
        assert_eq!(app.modal(), None);
    }

    #[tokio::test]
    async fn context_tabs_follow_model_input_order() {
        let mut app = test_app().await;
        app.context_view.open(context_snapshot());

        app.handle_key(key(KeyCode::Tab));
        assert_eq!(
            app.context_view.section,
            crate::app::ContextSection::Environment
        );
        app.handle_key(key(KeyCode::Tab));
        assert_eq!(
            app.context_view.section,
            crate::app::ContextSection::Messages
        );
    }

    /// 上下文页管理动作：c 压缩、b 回退（关页开回退列表）、x 清空两段确认
    #[tokio::test]
    async fn context_page_management_actions() {
        use crate::app::async_ops::BackendCommand;

        let mut app = test_app().await;
        app.context_view.open(context_snapshot());

        app.handle_key(key(KeyCode::Char('c')));
        assert!(
            matches!(
                app.drain_backend_commands().pop().map(|c| c.command),
                Some(BackendCommand::Compact { .. })
            ),
            "c 应发起压缩"
        );

        app.handle_key(key(KeyCode::Char('x')));
        assert!(app.context_view.confirm_clear, "第一击只进确认态");
        app.handle_key(key(KeyCode::Char('j')));
        assert!(!app.context_view.confirm_clear, "其它键取消确认");

        app.handle_key(key(KeyCode::Char('x')));
        app.handle_key(key(KeyCode::Char('x')));
        assert!(!app.context_view.open, "清空后关页");
        assert!(
            matches!(
                app.drain_backend_commands().pop().map(|c| c.command),
                Some(BackendCommand::Clear { .. })
            ),
            "第二击 x 才发清空"
        );

        app.context_view.open(context_snapshot());
        app.handle_key(key(KeyCode::Char('b')));
        assert!(!app.context_view.open, "回退要关上下文页");
        assert!(
            matches!(
                app.drain_backend_commands().pop().map(|c| c.command),
                Some(BackendCommand::RewindPoints { .. })
            ),
            "b 应打开回退点列表"
        );
    }

    /// 审批防误触：弹卡最初 200ms 内的按键不作数——打字途中的回车不等于允许
    #[tokio::test]
    async fn approval_ignores_keys_during_grace_window() {
        let mut app = test_app().await;
        app.agent.pending_permission = Some(crate::app::PendingPermission::new(
            "shell_exec".into(),
            serde_json::json!({}),
            "需要确认".into(),
            wem_protocol::wire::agent::permission::DecisionReasonView::Default,
            vec![],
        ));
        app.handle_approval_key(key(KeyCode::Enter));
        assert!(
            app.drain_backend_commands().is_empty(),
            "防误触窗口内的回车不判为「允许」"
        );
    }

    /// Ctrl+O 展开完整参数（安全审查看全待批原文的入口；窗口过后按键正常生效）
    #[tokio::test]
    async fn approval_ctrl_o_toggles_full_params() {
        let mut app = test_app().await;
        let mut ctx = crate::app::PendingPermission::new(
            "shell_exec".into(),
            serde_json::json!({"command": "rm -rf /tmp/x"}),
            "需要确认".into(),
            wem_protocol::wire::agent::permission::DecisionReasonView::Default,
            vec![],
        );
        ctx.shown_at = Instant::now() - std::time::Duration::from_secs(1);
        app.agent.pending_permission = Some(ctx);
        app.handle_approval_key(ctrl('o'));
        assert!(
            app.agent.pending_permission.as_ref().unwrap().expanded,
            "Ctrl+O 应展开完整参数"
        );
        app.handle_approval_key(ctrl('o'));
        assert!(
            !app.agent.pending_permission.as_ref().unwrap().expanded,
            "再按收起"
        );
    }

    // ─── 模型浮层里的思考档位（←/→ 挑待生效档，Enter 与模型一起交）─────

    use wem_protocol::settings::ThinkingLevelConfig;
    use wem_protocol::wire::agent::config::ThinkingSourceView;

    /// 一个模型的清单条目：能选的档由参数给，跟随下层的生效档是 medium
    fn model(
        model: &str,
        levels: &[ThinkingLevelConfig],
    ) -> wem_protocol::wire::agent::model::ModelEntryView {
        crate::tests::model_entry(model, ThinkingLevelConfig::Medium, levels)
    }

    const ALL_LEVELS: [ThinkingLevelConfig; 4] = [
        ThinkingLevelConfig::Off,
        ThinkingLevelConfig::Low,
        ThinkingLevelConfig::Medium,
        ThinkingLevelConfig::High,
    ];

    /// ←/→ 在高亮模型能选的档里循环待生效档：从界面此刻显示的那一档起走，
    /// 到头回到开头；动过之后来源是会话。模型不思考（只有 off）时 ←/→ 不动
    #[tokio::test]
    async fn left_and_right_cycle_the_pending_thinking_level() {
        let mut app = test_app().await;
        app.agent.models = vec![model("glm/glm-5.3", &ALL_LEVELS)];
        app.open_model_picker();
        assert_eq!(app.picker.pending_thinking, None, "刚打开是没动过");
        assert_eq!(
            app.picker_thinking().map(|row| row.level),
            Some(ThinkingLevelConfig::Medium),
            "没动过时显示的是这一条的跟随下层档"
        );

        app.handle_key(key(KeyCode::Right));
        assert_eq!(app.picker.pending_thinking, Some(ThinkingLevelConfig::High));
        app.handle_key(key(KeyCode::Right));
        assert_eq!(
            app.picker.pending_thinking,
            Some(ThinkingLevelConfig::Off),
            "最高档再往右回到 off"
        );
        app.handle_key(key(KeyCode::Left));
        assert_eq!(
            app.picker.pending_thinking,
            Some(ThinkingLevelConfig::High),
            "← 往回走一格"
        );
        assert_eq!(
            app.picker_thinking().and_then(|row| row.source),
            Some(ThinkingSourceView::Session),
            "动过之后来源是会话"
        );

        // 换到不思考的模型：能选的只有 off，没有下一档
        app.agent.models = vec![model("bare/bare-model", &[ThinkingLevelConfig::Off])];
        app.picker.pending_thinking = None;
        app.handle_key(key(KeyCode::Right));
        app.handle_key(key(KeyCode::Left));
        assert_eq!(app.picker.pending_thinking, None, "模型不思考：←/→ 不动");
    }

    /// 高亮换行时待生效档作废：那是给上一行挑的档，不能跟着落到下一个模型上
    #[tokio::test]
    async fn moving_the_highlight_resets_the_pending_thinking_level() {
        let mut app = test_app().await;
        app.agent.models = vec![
            model("a/a-model", &ALL_LEVELS),
            model("b/b-model", &ALL_LEVELS),
        ];
        app.open_model_picker();
        app.handle_key(key(KeyCode::Right));
        assert_eq!(app.picker.pending_thinking, Some(ThinkingLevelConfig::High));

        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.picker.selected, 1);
        assert_eq!(
            app.picker.pending_thinking, None,
            "换行：上一行挑的档不跟过去"
        );
    }

    /// Enter 一次提交模型与档位：没动过档位就不带 thinking（不改会话档），
    /// 按过 ←/→ 就与模型同一条命令发出
    #[tokio::test]
    async fn enter_commits_the_model_with_or_without_a_thinking_level() {
        use crate::app::async_ops::BackendCommand;

        let mut app = test_app().await;
        app.agent.models = vec![model("glm/glm-5.3", &ALL_LEVELS)];

        app.open_model_picker();
        app.drain_backend_commands();
        app.handle_key(key(KeyCode::Enter));
        assert!(
            matches!(
                app.drain_backend_commands().pop().map(|c| c.command),
                Some(BackendCommand::SetModel { model, agent_id: None, thinking: None, .. })
                    if model == "glm/glm-5.3"
            ),
            "没动过档位：只切模型，会话档保持原样"
        );

        app.open_model_picker();
        app.drain_backend_commands();
        app.handle_key(key(KeyCode::Right));
        app.handle_key(key(KeyCode::Enter));
        assert!(
            matches!(
                app.drain_backend_commands().pop().map(|c| c.command),
                Some(BackendCommand::SetModel {
                    model,
                    agent_id: None,
                    thinking: Some(ThinkingLevelConfig::High),
                    ..
                }) if model == "glm/glm-5.3"
            ),
            "动过档位：模型与档位同一条命令交出去"
        );
    }

    /// 观察子 agent 时模型浮层只切模型：←/→ 不动档位、Enter 不带 thinking
    ///（daemon 不接受 agent_id 与 thinking 同现）
    #[tokio::test]
    async fn the_model_picker_never_sets_thinking_for_a_sub_agent() {
        use crate::app::ObserveTarget;
        use crate::app::async_ops::BackendCommand;

        let mut app = test_app().await;
        app.agent.models = vec![model("glm/glm-5.3", &ALL_LEVELS)];
        app.units
            .apply_roster(crate::tests::roster_with(&["s1"], &[]));
        app.units.set_observe(ObserveTarget::Sub("s1".into()));

        app.open_model_picker();
        app.drain_backend_commands();
        app.handle_key(key(KeyCode::Right));
        assert_eq!(
            app.picker.pending_thinking, None,
            "子 agent 视图里 ←/→ 不动档位"
        );
        app.handle_key(key(KeyCode::Enter));
        assert!(
            matches!(
                app.drain_backend_commands().pop().map(|c| c.command),
                Some(BackendCommand::SetModel { agent_id: Some(id), thinking: None, .. })
                    if id == "s1"
            ),
            "只切子 agent 的模型，不带思考档位"
        );
    }
}
