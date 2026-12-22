use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use wem_protocol::ContentBlockView;
use wem_protocol::wire::agent::message::{MessageKind, MessageView};
use wem_protocol::wire::agent::model::{ModelEntryView, model_part};
use wem_protocol::wire::agent::session::SessionSnapshot;
use wem_protocol::wire::agent::snapshot::{AgentHistoryEntryView, AgentHistoryPageView};

use crate::app::async_ops::BackendCommand;
use crate::app::{App, AppPhase, ChatEntry, ToolCallStatus, UnitsState, project_message};

/// 快照里的历史页：条目 + 更早一页的游标（None = 已经到底）
pub(crate) fn snapshot_history(snapshot: &SessionSnapshot) -> AgentHistoryPageView {
    snapshot.main_agent.history.clone()
}

fn page_messages(page: &AgentHistoryPageView) -> Vec<MessageView> {
    page.entries
        .iter()
        .filter_map(|entry| match entry {
            AgentHistoryEntryView::Message { message, .. } => Some(message.clone()),
            _ => None,
        })
        .collect()
}

impl App {
    /// 主会话滚到顶部时再向前扩一页。未装载的更早消息只在用户明确回看时
    /// 投影，TUI 启动不为整段历史解析 Markdown。
    pub(crate) fn load_older_history(&mut self) {
        if !matches!(self.units.observe, crate::app::ObserveTarget::Main)
            || self.main.scroll.offset != 0
        {
            return;
        }
        if let Some(entries) = self.history_window.load_older() {
            self.prepend_history(entries);
            return;
        }
        // 本地窗口翻完了：向 daemon 要更早一页。在途去重由总线的
        // SingleFlight（RequestKey::OlderHistory）承担，滚轮连按不会重复发
        let Some(cursor) = self.history_window.remote_cursor() else {
            return;
        };
        if self.agent.session_id.is_empty() {
            return;
        }
        let _ = self.request_backend(BackendCommand::OlderHistory {
            session_id: self.agent.session_id.clone(),
            agent_id: wem_protocol::wire::agent::kind::MAIN_AGENT_ID.to_string(),
            cursor,
        });
    }

    /// 前插历史条目：清掉按绝对行锚定的旧选区，并把视图锚回原来的位置
    pub(crate) fn prepend_history(&mut self, entries: Vec<ChatEntry>) {
        if entries.is_empty() {
            return;
        }
        // 前插会让所有视觉行号整体下移，按绝对行锚定的旧选区指向错内容——
        // 回看更早历史时清掉选区（低频操作，重选成本低于错位复制的风险）
        self.main.scroll.selection.clear();
        self.main.scroll.pending_copy = false;
        self.main.chat.prepend_entries(entries);
        self.main.scroll.auto_follow = false;
        // 前插会让内容整体下移：渲染侧把这批新行的行数补到 offset 上，
        // 视图才不会跳到新内容的最顶端。两次前插挤在同一帧（滚轮连按 + 拖选
        // 都会触发加载）时锚点要留在**最早**那次的水位：覆盖成最新的 last_total
        // 只会补回一页的差额，另一页把视图整体顶上去——「选着选着跳回之前的内容」
        self.main.scroll.anchor_before = Some(match self.main.scroll.anchor_before {
            Some(before) => before,
            None => self.main.scroll.last_total,
        });
        self.needs_redraw = true;
    }

    pub(crate) fn apply_older_history(&mut self, page: AgentHistoryPageView) {
        let entries = self.history_window.prepend_page(&page);
        if entries.is_empty() {
            return;
        }
        self.prepend_history(entries);
        self.toast = Some(("已加载更早记录".into(), std::time::Instant::now()));
    }

    /// 会话还有未落定的工作时，不能清空、回退或离开。斜杠命令会绕过 Esc
    /// 的分层处理，这里守住同一条边界
    pub(crate) fn session_has_unsettled_work(&self) -> bool {
        self.phase.is_busy()
            || self.agent.pending_permission.is_some()
            || self.agent.pending_question.is_some()
            || !self.agent.queued_inputs.is_empty()
    }

    /// 拒绝会话历史变更，并给同一个操作提示。Esc 与斜杠命令共用这条守卫
    pub(crate) fn refuse_session_change(&mut self) -> bool {
        if !self.session_has_unsettled_work() {
            return false;
        }
        self.toast = Some(("先中断本轮并取回排队输入".into(), std::time::Instant::now()));
        self.needs_redraw = true;
        true
    }

    /// 空闲会话页返回启动页；列表由 tick 懒刷新，避免按键路径阻塞。
    pub(crate) fn return_to_landing(&mut self) {
        if self.refuse_session_change() {
            return;
        }
        self.reset_to_landing();
    }

    /// 丢弃当前会话视图并回到启动页。调用方已经确认会话不可继续
    /// （主动退出或内核明确返回 NotFound）；普通切页守卫留在 return_to_landing。
    pub(crate) fn reset_to_landing(&mut self) {
        self.agent.client.clear_focus();
        self.agent.session_id.clear();
        self.main.chat.clear();
        self.history_window.clear();
        self.main.scroll.offset = 0;
        self.main.scroll.auto_follow = true;
        // 选区是视图状态：离开视图就清——留着的话启动页 Ctrl+C 会先撞上
        // 「有选区就复制」分支（启动页永不消费 pending_copy），连退都退不出
        self.main.scroll.selection.clear();
        self.main.scroll.pending_copy = false;
        self.main.scroll.copied_text = None;
        self.units = UnitsState::new();
        self.agent.queued_inputs.clear();
        self.agent.pending_permission = None;
        self.agent.pending_question = None;
        // 对话上面已经整表清空，这里收的只是本轮运行态（计时 / 重试 / 取消），
        // 没有可落成条目的流式残余
        self.finish_run(None);
        self.env.reset_usage();
        self.picker.close();
        self.context_view.close();
        self.landing_state.reset();
        self.input.clear();
        self.landing = true;
        self.invalidate_session_requests();
        self.request_reload_sessions();
        self.needs_redraw = true;
    }

    /// 落盘 TUI 本地状态（当前会话 + 命令统计 + 输入历史）。
    /// 调用方一律走这里——参数组装只写一处
    pub(crate) fn save_state(&self) {
        save_tui_state(
            &self.agent.session_id,
            &self.env.working_dir.to_string_lossy(),
            &self.command_stats,
            &self.input.history,
            &self.env.theme_name,
        );
    }

    /// 按 scope 重新拉会话列表；结果回填时同时校验 scope，旧列表不会串页。
    pub(crate) fn request_reload_sessions(&mut self) {
        let folder = match self.landing_state.scope {
            crate::app::LandingScope::Folder => {
                Some(self.env.working_dir.to_string_lossy().into_owned())
            }
            crate::app::LandingScope::All => None,
        };
        let _ = self.request_backend(BackendCommand::ListSessions { folder });
    }

    /// /model 无参：模型选择浮层（选中项定位到「当前视角的模型」——观察子
    /// agent 时是它自己的模型，主视图是会话模型）
    ///
    /// 打开看到的是 daemon 此刻的清单：缓存只用来让第一帧立刻有东西，打开时经
    /// 后台拉一次 agent.model.list——wem.json 热重载不会通知到 TUI，只读缓存的
    /// 话手改配置加的端点永远进不了这张表。清单到达时保住高亮（见 apply_model_list）
    pub(crate) fn open_model_picker(&mut self) {
        self.picker.selected = self.current_model_index().unwrap_or(0);
        // 上一次浮层里没提交的档位不跟到这一次（每次打开都是「没动过」）
        self.picker.pending_thinking = None;
        self.picker.open(crate::app::OverlayKind::Model);
        let _ = self.request_backend(BackendCommand::ListModels);
    }

    // ─── 模型名：清单条目的身份与配置写法 ────────────────────

    /// 清单里指到「这个模型」的那一条。模型名有两种写法：条目全名
    /// <端点>/<模型>（清单条目就是这个形状，同名模型多家声明时配置里存的也是
    /// 它）与裸模型名（全目录只有一家声明时配置里存的、子 agent 的 roster 行
    /// 报的都是它）。裸名只在清单里恰好一条的模型部分对得上时才算指到那一家
    /// ——多家声明同名时它指哪家无从得知，不能挑第一条，也不能把几条都当成当前
    pub(crate) fn model_entry_index(&self, model: &str) -> Option<usize> {
        if let Some(index) = self
            .agent
            .models
            .iter()
            .position(|entry| entry.model == model)
        {
            return Some(index);
        }
        let mut same = self
            .agent
            .models
            .iter()
            .enumerate()
            .filter(|(_, entry)| model_part(&entry.model) == model);
        match (same.next(), same.next()) {
            (Some((index, _)), None) => Some(index),
            _ => None,
        }
    }

    /// 当前视角的模型在清单里的那一条（主视图 = 会话模型，观察子 agent 时 =
    /// 它 roster 行上的模型）
    pub(crate) fn current_model_index(&self) -> Option<usize> {
        self.viewpoint_model()
            .and_then(|model| self.model_entry_index(&model))
    }

    /// 模型部分等于 `part` 的清单条目：选择串按第一个 `/` 切开取模型部分，同名
    /// 多端点声明时全部列出来——配置写法与歧义提示都按它判
    fn entries_with_model_part(&self, part: &str) -> Vec<&ModelEntryView> {
        self.agent
            .models
            .iter()
            .filter(|entry| model_part(&entry.model) == part)
            .collect()
    }

    /// 一条清单条目在配置里的写法：全目录只有这一家声明这个模型名时是裸模型名，
    /// 多家声明同名时是全名 <端点>/<模型>。与内核 model_reference 同一条规则，
    /// 判据取清单（同名条目有几条）——界面只看得见清单
    pub(crate) fn model_reference(&self, entry: &str) -> String {
        let bare = model_part(entry);
        let same = self.entries_with_model_part(bare);
        match same.as_slice() {
            [only] if only.model == entry => bare.to_string(),
            _ => entry.to_string(),
        }
    }

    /// /model <名字> 的解析：全名与裸模型名都认，落成清单里那一条全名（发给
    /// daemon 的选择串）。裸名多端点歧义时点名让人写全名——猜一家就是悄悄改
    /// 错了端点的模型
    pub(crate) fn resolve_model_selection(&self, name: &str) -> Result<String, String> {
        if let Some(index) = self.model_entry_index(name) {
            return Ok(self.agent.models[index].model.clone());
        }
        let same = self.entries_with_model_part(name);
        if same.len() > 1 {
            return Err(format!(
                "模型 '{name}' 由多个端点声明，请写全名：{}",
                same.iter()
                    .map(|entry| entry.model.as_str())
                    .collect::<Vec<_>>()
                    .join("、")
            ));
        }
        Err(format!("模型 '{name}' 未注册（/model 查看可用）"))
    }

    /// daemon 的模型清单到了：运行期 self.agent.models 只在这里写（启动首拉除外；
    /// 打开 /model 的刷新与保存配置后的回读都走它）。浮层开着时保住高亮——原来选中
    /// 的条目还在就还选它，不在就退到当前视角的模型（同一条解析：全名直接对条目，
    /// 裸名只在清单里恰好一条对得上时算数），再不行第一项；用户正在移动的高亮
    /// 不能被重置到 0。高亮换行时上一行挑的待生效思考档作废。拉不到（离线）时
    /// 缓存照旧、浮层照常开着并给一条 toast；缓存也是空的话没有东西可显示，关掉
    /// 空浮层并说明。daemon 说没有模型同理
    pub(crate) fn apply_model_list(&mut self, result: Result<Vec<ModelEntryView>, String>) {
        let models = match result {
            Ok(models) => models,
            Err(e) => {
                if self.agent.models.is_empty() {
                    if self.picker.kind == crate::app::OverlayKind::Model {
                        self.picker.close();
                    }
                    self.main.chat.push_entry(ChatEntry::SystemInfo {
                        text: format!("读取模型清单失败：{e}"),
                    });
                } else {
                    self.toast = Some((
                        format!("模型清单刷新失败，显示的是上次的清单：{e}"),
                        std::time::Instant::now(),
                    ));
                }
                return;
            }
        };
        let highlighted = self
            .agent
            .models
            .get(self.picker.selected)
            .map(|entry| entry.model.clone());
        self.agent.models = models;
        if self.picker.open && self.picker.kind == crate::app::OverlayKind::Model {
            if self.agent.models.is_empty() {
                self.picker.close();
                self.main.chat.push_entry(ChatEntry::SystemInfo {
                    text: "没有可用模型（检查 wem.json endpoints）".into(),
                });
                return;
            }
            let current = self.current_model_index();
            self.picker.selected = highlighted
                .as_deref()
                .and_then(|m| self.agent.models.iter().position(|x| x.model == m))
                .or(current)
                .unwrap_or(0);
            // 高亮换了行（原来选中的条目不在清单里了，或退到了当前模型）：上
            // 一行挑的待生效档不能跟到这一行去
            let now = self
                .agent
                .models
                .get(self.picker.selected)
                .map(|entry| entry.model.clone());
            if now != highlighted {
                self.picker.pending_thinking = None;
            }
        }
    }

    /// ? / /help：帮助浮层（按键速查 + 命令列表）
    pub(crate) fn open_help_overlay(&mut self) {
        self.picker.selected = 0;
        self.picker.open(crate::app::OverlayKind::Help);
    }

    pub(crate) fn request_destroy_session(&mut self, session_id: String) {
        let _ = self.request_backend(BackendCommand::DestroySession { session_id });
    }

    pub(crate) fn request_search(&mut self, query: String) {
        let session_id = self.agent.session_id.clone();
        let _ = self.request_backend(BackendCommand::Search { session_id, query });
    }

    fn rewind_session_id(&mut self) -> Option<String> {
        if !matches!(self.units.observe, crate::app::ObserveTarget::Main) {
            self.toast = Some((
                "回退作用于主对话，先切回主 Agent".into(),
                std::time::Instant::now(),
            ));
            self.needs_redraw = true;
            return None;
        }
        Some(self.agent.session_id.clone())
    }

    pub(crate) fn request_rewind_picker(&mut self) {
        let Some(session_id) = self.rewind_session_id() else {
            return;
        };
        let _ = self.request_backend(BackendCommand::RewindPoints { session_id });
    }

    pub(crate) fn request_rewind(&mut self, point_id: String) {
        let Some(session_id) = self.rewind_session_id() else {
            return;
        };
        let _ = self.request_backend(BackendCommand::Rewind {
            session_id,
            point_id,
        });
    }

    /// 本地先清保证即时反馈；服务端清空在有序会话 lane 中执行。
    pub(crate) fn request_clear_session(&mut self) {
        let session_id = self.agent.session_id.clone();
        let _ = self.request_backend(BackendCommand::Clear { session_id });
    }

    pub(crate) fn request_resume_session(&mut self, session_id: String) {
        // 记下用户点开的会话：加载结果按它判归属（见 AsyncState::pending_load）
        self.async_state.pending_load = Some(session_id.clone());
        let _ = self.request_backend(BackendCommand::LoadSession { session_id });
    }

    /// 新建一块空地：会话在第一句话发出时才建立（见 request_main_agent）——
    /// 这里若立刻建会话，每点一次「新建」都在库里留一个看不见的空会话
    pub(crate) fn request_new_session(&mut self) {
        self.agent.session_id.clear();
        self.async_state.pending_load = None;
        self.main.chat.clear();
        self.history_window.clear();
        self.agent.queued_inputs.clear();
        self.agent.pending_permission = None;
        self.agent.pending_question = None;
        self.units = crate::app::UnitsState::new();
        self.context_view.close();
        self.phase = AppPhase::Idle;
        self.picker.close();
        self.needs_redraw = true;
    }

    pub(crate) fn request_stats(&mut self) {
        let _ = self.request_backend(BackendCommand::Stats);
    }

    pub(crate) fn request_context(&mut self) {
        if self.agent.session_id.is_empty() {
            self.toast = Some(("尚未进入会话".into(), std::time::Instant::now()));
            return;
        }
        let agent_id = match &self.units.observe {
            crate::app::ObserveTarget::Main => {
                wem_protocol::wire::agent::kind::MAIN_AGENT_ID.to_string()
            }
            crate::app::ObserveTarget::Sub(agent_id) => agent_id.clone(),
            crate::app::ObserveTarget::Task(_) => {
                self.toast = Some((
                    "任务视图没有上下文快照；切回 Agent 后再查看".into(),
                    std::time::Instant::now(),
                ));
                return;
            }
        };
        let _ = self.request_backend(BackendCommand::ContextSnapshot {
            session_id: self.agent.session_id.clone(),
            agent_id,
        });
    }

    pub(crate) fn apply_stats_result(
        &mut self,
        result: Result<wem_protocol::wire::agent::stats::StatsSnapshot, String>,
    ) {
        match result {
            Ok(stats) => {
                let mut lines = vec![
                    format!(
                        "步数 {} · 完成 {} · 出错 {} · 取消 {}",
                        stats.total_steps, stats.completed, stats.errors, stats.cancelled
                    ),
                    format!(
                        "Tokens — in {} · out {}",
                        stats.total_tokens_in, stats.total_tokens_out
                    ),
                ];
                if !stats.tools.is_empty() {
                    lines.push("工具调用:".to_string());
                    for (name, calls, errors) in &stats.tools {
                        let err = if *errors > 0 {
                            format!("（{} 失败）", errors)
                        } else {
                            String::new()
                        };
                        lines.push(format!("  {name} × {calls} {err}"));
                    }
                }
                self.main.chat.push_entry(ChatEntry::SystemInfo {
                    text: lines.join("\n"),
                });
            }
            Err(e) => self.main.chat.push_entry(ChatEntry::Error {
                text: format!("stats 失败: {e}"),
            }),
        }
    }
}

// ─── TUI 本地状态（上次会话记忆）────────────────────────────

/// 状态文件路径：~/.wem/tui-state.json（跨启动记忆 last_session_id；
/// 与 daemon 数据同根，统一走 paths::data_root）
fn state_file_path() -> std::path::PathBuf {
    wem_layout::data_root().join("tui-state.json")
}

/// TUI 本地状态（接续校验要同时匹配会话存在与文件夹一致；
/// command_stats 驱动命令补全按使用频率排序；
/// history 供 Ctrl+R 历史搜索跨启动使用）。
///
/// 字段名就是 tui-state.json 的键——一次声明，读写共用。写入用 json! 手打
/// 键名、读取用字符串查、字段再声明一遍的话，三处任一漂移都不报错，只是
/// 下次启动悄悄丢了记忆
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct TuiState {
    pub last_session_id: String,
    /// 上次会话的 folder 字符串。None = 没有记忆（旧文件里也可能是空串——
    /// 空串与任何真实 folder 都不相等，接续校验自然不命中）
    pub folder: Option<String>,
    pub command_stats: HashMap<String, u64>,
    pub history: Vec<String>,
    /// 界面主题名（空 = 默认）。TUI 自己的偏好，不进 wem.json
    pub theme: String,
}

/// 全量落盘（id/folder/命令使用计数/输入历史一起写，防互相覆盖）。
/// 写失败不阻断退出——下次启动读不到就是「没有记忆」
pub(crate) fn save_tui_state(
    id: &str,
    folder: &str,
    command_stats: &HashMap<String, u64>,
    history: &[String],
    theme: &str,
) {
    let state = TuiState {
        last_session_id: id.to_string(),
        folder: (!folder.is_empty()).then(|| folder.to_string()),
        command_stats: command_stats.clone(),
        history: history.to_vec(),
        theme: theme.to_string(),
    };
    let path = state_file_path();
    let _ = std::fs::create_dir_all(path.parent().unwrap_or(&path));
    if let Ok(body) = serde_json::to_string(&state) {
        let _ = std::fs::write(&path, body);
    }
}

/// 读回本地状态。文件不存在 / 损坏 / 缺字段都回落默认（字段全有 Default），
/// 一条反序列化完成（不逐键 get + 逐字段兜底）
pub(crate) fn load_tui_state() -> TuiState {
    std::fs::read_to_string(state_file_path())
        .ok()
        .and_then(|body| serde_json::from_str(&body).ok())
        .unwrap_or_default()
}

// ─── 会话恢复重建 ──────────────────────────────────────────

const HISTORY_INITIAL_MESSAGES: usize = 160;
const HISTORY_INITIAL_BYTES: usize = 192 * 1024;
const HISTORY_PAGE_MESSAGES: usize = 80;
const HISTORY_PAGE_BYTES: usize = 96 * 1024;

/// 恢复会话时保留的完整消息集与当前可见窗口。TUI 启动不需要把几年的对话
/// 一次性解析成 Markdown；先投影最近一段，用户滚到顶端再向前追加。
#[derive(Default)]
pub(crate) struct HistoryWindow {
    messages: Vec<MessageView>,
    start: usize,
    /// 更早一页的游标（快照与前缀分页接口给）；None = 已经到底
    older_cursor: Option<String>,
}

impl HistoryWindow {
    pub(crate) fn new(messages: Vec<MessageView>) -> Self {
        let start = choose_history_start(
            &messages,
            messages.len(),
            HISTORY_INITIAL_MESSAGES,
            HISTORY_INITIAL_BYTES,
        );
        Self {
            messages,
            start,
            older_cursor: None,
        }
    }

    pub(crate) fn from_page(page: &AgentHistoryPageView) -> Self {
        let mut window = Self::new(page_messages(page));
        window.older_cursor = page.next_cursor.clone();
        window
    }

    pub(crate) fn entries(&self) -> Vec<ChatEntry> {
        rebuild_entries(&self.messages[self.start..])
    }

    pub(crate) fn has_older(&self) -> bool {
        self.start > 0
    }

    /// 本地窗口翻完了吗？翻完了给出远端游标（None = 真的到底，没有更早的了）
    pub(crate) fn remote_cursor(&self) -> Option<String> {
        (self.start == 0)
            .then(|| self.older_cursor.clone())
            .flatten()
    }

    /// 向前扩一页，返回需要插到现有 ChatState 顶部的条目。
    pub(crate) fn load_older(&mut self) -> Option<Vec<ChatEntry>> {
        if !self.has_older() {
            return None;
        }
        let end = self.start;
        let start = choose_history_start(
            &self.messages,
            end,
            HISTORY_PAGE_MESSAGES,
            HISTORY_PAGE_BYTES,
        );
        self.start = start;
        Some(rebuild_entries(&self.messages[start..end]))
    }

    pub(crate) fn clear(&mut self) {
        self.messages.clear();
        self.start = 0;
        self.older_cursor = None;
    }

    /// 前插一页远端更早历史，返回要插到顶部的条目。
    /// 已装载窗口整体后移：start 同步加上新插入的条数
    pub(crate) fn prepend_page(&mut self, page: &AgentHistoryPageView) -> Vec<ChatEntry> {
        let older = page_messages(page);
        self.older_cursor = page.next_cursor.clone();
        if older.is_empty() {
            return Vec::new();
        }
        let entries = rebuild_entries(&older);
        self.start += older.len();
        self.messages.splice(0..0, older);
        entries
    }
}

/// 从 end 向前选一页的起点（对齐用户轮次边界）。
/// end > 0 时返回值必小于 end：enough 判据只在 start < end 时可能为真，
/// 首轮必回退至少一格——调用方无需处理 start == end 的返回
fn choose_history_start(
    messages: &[MessageView],
    end: usize,
    max_messages: usize,
    max_bytes: usize,
) -> usize {
    let mut start = end;
    let mut bytes: usize = 0;
    while start > 0 {
        let cost = message_cost(&messages[start - 1]);
        let enough =
            end - start >= max_messages || (start < end && bytes.saturating_add(cost) > max_bytes);
        if enough {
            break;
        }
        bytes = bytes.saturating_add(cost);
        start -= 1;
    }
    // 从一轮用户输入之前开始，避免只恢复半轮或让工具 result 落空。
    while start > 0 && !is_user_turn_start(&messages[start]) {
        start -= 1;
    }
    start
}

fn is_user_turn_start(message: &MessageView) -> bool {
    message.kind() == MessageKind::User
        && message
            .content()
            .iter()
            .any(|block| matches!(block, ContentBlockView::Text { .. }))
        && !message
            .content()
            .iter()
            .any(|block| matches!(block, ContentBlockView::ToolResult { .. }))
}

fn message_cost(message: &MessageView) -> usize {
    message
        .content()
        .iter()
        .map(|block| match block {
            ContentBlockView::Text { text } | ContentBlockView::Thinking { text, .. } => text.len(),
            ContentBlockView::ToolUse { input, name, .. } => name.len() + input.to_string().len(),
            ContentBlockView::ToolResult { content, .. } => content
                .iter()
                .map(|sub| match sub {
                    ContentBlockView::Text { text } => text.len(),
                    ContentBlockView::Image { path } => path.len(),
                    _ => 0,
                })
                .sum(),
            ContentBlockView::Image { path } => path.len(),
        })
        .sum()
}

/// 把会话历史消息重建为 UI 条目（恢复会话时的画面重建）。
/// 文字类条目经 project_message 投影——与实时路径（InputClaimed）同一份
/// 显示协议；工具卡是跨消息的配对逻辑（tool_use 建卡、tool_result 回填），
/// 单条投影装不下，留在本函数
pub(crate) fn rebuild_entries(messages: &[MessageView]) -> Vec<ChatEntry> {
    let mut entries = Vec::new();
    let mut tool_index: HashMap<String, usize> = HashMap::new();
    for msg in messages {
        if let Some(entry) = project_message(msg) {
            entries.push(entry);
        }
        // 工具配对（跨消息状态）：assistant 的 tool_use 建卡；后续消息里的
        // tool_result 块回填对应卡片。与正文投影正交
        match msg.kind() {
            MessageKind::Assistant => {
                for block in msg.content() {
                    let ContentBlockView::ToolUse { id, name, input } = block else {
                        continue;
                    };
                    tool_index.insert(id.clone(), entries.len());
                    // 历史重建的卡片无真实开始时刻、也无真实耗时；状态随后被
                    // 配对的 tool_result 回填为 Done/Error，占位值不会被显示
                    //（完成态默认不报耗时）
                    entries.push(ChatEntry::ToolCard {
                        id: id.clone(),
                        name: name.clone(),
                        args_summary: crate::app::summarize_args(name, input),
                        status: ToolCallStatus::Running,
                        result: None,
                        // 模型给的一句话说明（实时路径走工具自报 summary，
                        // 这里从参数补——同一张卡在恢复前后一个样）
                        summary: crate::app::args_description(input),
                        progress: None,
                        started: std::time::Instant::now(),
                        duration: None,
                    });
                }
            }
            // tool_result 挂在 user 侧（非 assistant 消息）——按 id 回填卡片
            _ => {
                for block in msg.content() {
                    let ContentBlockView::ToolResult {
                        tool_use_id,
                        content,
                        is_error,
                        artifact,
                        task_id: _,
                    } = block
                    else {
                        continue;
                    };
                    if let Some(&idx) = tool_index.get(tool_use_id)
                        && let ChatEntry::ToolCard { status, result, .. } = &mut entries[idx]
                    {
                        *status = if *is_error {
                            ToolCallStatus::Error
                        } else {
                            ToolCallStatus::Done
                        };
                        // 文字子块拼结果文本；图片子块附路径标注
                        //（终端内嵌图片渲染是后续课题，先占位）
                        let mut text = String::new();
                        for sub in content {
                            match sub {
                                ContentBlockView::Text { text: t } => text.push_str(t),
                                ContentBlockView::Image { path } => {
                                    text.push_str(&format!("\n[image] {path}"));
                                }
                                _ => {}
                            }
                        }
                        if let Some(artifact) = artifact {
                            text.push('\n');
                            text.push_str(&artifact.model_reference());
                        }
                        *result = Some(text);
                    }
                }
            }
        }
    }
    // 收尾：仍为 Running 的 ToolCard = 历史里没有对应 tool_result（loop 中断/
    // 崩溃残留，如被 kill 的 shell 命令）。与实时落定共用一份实现
    crate::app::chat::settle_stuck_entries(&mut entries, "（未完成，进程中断）");
    entries
}

// ─── 命令后台执行（/permissions /compact /diff）────────────

impl App {
    pub(crate) fn request_permissions(&mut self) {
        let session_id = self.agent.session_id.clone();
        let _ = self.request_backend(BackendCommand::Permissions { session_id });
    }

    pub(crate) fn apply_permissions_result(
        &mut self,
        result: Result<wem_protocol::wire::agent::permission::PermissionSnapshotView, String>,
    ) {
        match result {
            Ok(snapshot) => {
                // 首行先说「会不会被打扰」——用户最常问的就是这个；
                // 规则明细跟在后面
                let mut lines = vec![if snapshot.bypass {
                    "权限：免打扰已开（跳过 ask 规则；deny 与 Forbid 仍生效）".to_string()
                } else {
                    "权限：免打扰关（ask 规则会询问）".to_string()
                }];
                lines.push("规则（deny 组在前，组内 Session > Folder > Global）".to_string());
                let rules = &snapshot.rules;
                if rules.is_empty() {
                    lines.push("  （无规则）".into());
                }
                for rule in rules {
                    let behavior = match rule.behavior {
                        wem_protocol::wire::agent::permission::BehaviorView::Deny => "deny",
                        wem_protocol::wire::agent::permission::BehaviorView::Ask => "ask",
                        wem_protocol::wire::agent::permission::BehaviorView::Allow => "allow",
                    };
                    let source = match rule.source {
                        wem_protocol::wire::agent::permission::RuleSourceView::Global => "global",
                        wem_protocol::wire::agent::permission::RuleSourceView::Folder => "folder",
                        wem_protocol::wire::agent::permission::RuleSourceView::Session => "session",
                    };
                    let content = rule
                        .value
                        .rule_content
                        .as_deref()
                        .map(|content| format!("({content})"))
                        .unwrap_or_default();
                    lines.push(format!(
                        "  {:<5} {:<8} {}{}",
                        behavior, source, rule.value.tool_name, content
                    ));
                }
                self.main.chat.push_entry(ChatEntry::SystemInfo {
                    text: lines.join("\n"),
                });
            }
            Err(e) => self.main.chat.push_entry(ChatEntry::Error {
                text: format!("permissions 失败: {e}"),
            }),
        }
    }

    /// /compact 走独立命令。RPC 只回接受或拒绝：接受后的「正在压缩」由结果处理
    /// 推入，拒绝直接给原因。总线只防连击；压缩进行中 daemon 以 Running 拒绝第二次
    pub(crate) fn request_compact(&mut self) {
        let session_id = self.agent.session_id.clone();
        if !self.request_backend(BackendCommand::Compact { session_id }) {
            self.main.chat.push_entry(ChatEntry::SystemInfo {
                text: "压缩已在后台进行，请稍候".into(),
            });
        }
    }

    pub(crate) fn request_diff(&mut self) {
        let working_dir = self.env.working_dir.clone();
        let _ = self.request_backend(BackendCommand::Diff { working_dir });
    }
}

#[cfg(test)]
mod tests {
    use super::{HistoryWindow, is_user_turn_start};
    use crate::app::ChatEntry;
    use crate::app::ObserveTarget;
    use crate::app::async_ops::{BackendCommand, CommandBus};
    use crate::tests::{model_entry, test_app, test_app_with_daemon};
    use wem_protocol::wire::agent::config::ThinkingLevelView;
    use wem_protocol::wire::agent::message::MessageView;
    use wem_protocol::wire::agent::session::CreateSessionRequest;

    /// 模型清单条目夹具：全档模型（off / low / medium / high 都能选），跟随下层
    /// 的生效档是 medium
    fn entry(model: &str) -> wem_protocol::wire::agent::model::ModelEntryView {
        model_entry(
            model,
            ThinkingLevelView::Medium,
            &[
                ThinkingLevelView::Off,
                ThinkingLevelView::Low,
                ThinkingLevelView::Medium,
                ThinkingLevelView::High,
            ],
        )
    }

    #[tokio::test]
    async fn context_request_uses_the_observed_agent() {
        let mut app = test_app().await;
        app.units.set_observe(ObserveTarget::Sub("sub-1".into()));

        app.request_context();

        let command = app
            .drain_backend_commands()
            .pop()
            .expect("应提交上下文请求");
        assert!(matches!(
            command.command,
            BackendCommand::ContextSnapshot { agent_id, .. } if agent_id == "sub-1"
        ));
    }

    #[tokio::test]
    async fn context_request_is_not_sent_for_a_task_view() {
        let mut app = test_app().await;
        app.units.set_observe(ObserveTarget::Task("task-1".into()));

        app.request_context();

        assert!(app.drain_backend_commands().is_empty());
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|(text, _)| text.contains("任务视图没有上下文快照"))
        );
    }

    #[tokio::test]
    async fn rewind_picker_is_main_conversation_only() {
        let mut app = test_app().await;
        app.units.set_observe(ObserveTarget::Sub("sub-1".into()));

        app.request_rewind_picker();

        assert!(app.drain_backend_commands().is_empty());
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|(text, _)| text.contains("回退作用于主对话"))
        );
    }

    #[tokio::test]
    async fn context_result_opens_the_page() {
        let mut app = test_app().await;
        app.request_context();
        let mut bus = crate::app::async_ops::CommandBus::spawn(app.agent.client.clone());
        for command in app.drain_backend_commands() {
            bus.send(command).unwrap();
        }
        let result = bus.test_result().await.expect("后台结果");
        app.apply_backend_result(result);

        assert!(app.context_view.open);
        assert_eq!(
            app.context_view
                .snapshot
                .as_ref()
                .map(|snapshot| snapshot.agent_id.as_str()),
            Some(wem_protocol::wire::agent::kind::MAIN_AGENT_ID)
        );
    }

    /// 恢复会话把 env.model 同步为「该会话的模型」：会话级覆盖可能不同于全局
    /// 默认——这正是「设了模型、重启后又回去」的来源
    #[tokio::test]
    async fn resume_syncs_model_from_session_config() {
        let mut app = test_app().await; // 默认模型 = "test"
        app.env.model = "stale".into();
        let id = app
            .agent
            .client
            .create_session(Some(CreateSessionRequest {
                model: Some("test".into()),
                folder: Some(app.env.working_dir.to_string_lossy().into_owned()),
                ..Default::default()
            }))
            .await
            .expect("建会话应成功");
        app.request_resume_session(id);
        let mut bus = crate::app::async_ops::CommandBus::spawn(app.agent.client.clone());
        for command in app.drain_backend_commands() {
            bus.send(command).unwrap();
        }
        let result = bus.test_result().await.expect("后台结果");
        app.apply_backend_result(result);
        assert_eq!(app.env.model, "test", "恢复会话应把模型同步为会话配置里的");
    }

    #[test]
    fn history_window_starts_on_a_user_turn_and_pages_backward() {
        let mut messages = Vec::new();
        for i in 0..300 {
            messages.push(MessageView::user(format!("user-{i}")));
            messages.push(MessageView::assistant(format!("assistant-{i}")));
        }

        let mut history = HistoryWindow::new(messages);
        assert!(history.has_older());
        assert!(
            is_user_turn_start(&history.messages[history.start]),
            "恢复窗口必须从完整用户轮次开始"
        );
        let old_start = history.start;
        let older = history.load_older().expect("应能加载更早一页");
        assert!(!older.is_empty());
        assert!(history.start < old_start);
        assert!(
            is_user_turn_start(&history.messages[history.start]),
            "扩页后仍从用户轮次开始"
        );
    }

    /// tui-state 的 schema 只有一份：字段名即 JSON 键，写出去能原样读回来。
    /// 写入手打键名、读取字符串查、字段再声明一遍的话，任一处改名都不报错，
    /// 只是下次启动悄悄丢了记忆
    #[test]
    fn tui_state_round_trips_through_one_schema() {
        let state = super::TuiState {
            last_session_id: "s1".into(),
            folder: Some("/w".into()),
            command_stats: std::collections::HashMap::from([("/help".to_string(), 3u64)]),
            history: vec!["上一句".into()],
            theme: "tokyo".into(),
        };
        let json = serde_json::to_value(&state).expect("TuiState 可序列化");
        for key in [
            "last_session_id",
            "folder",
            "command_stats",
            "history",
            "theme",
        ] {
            assert!(json.get(key).is_some(), "写出缺键 {key}");
        }

        let back: super::TuiState = serde_json::from_value(json).expect("能读回自己写的文件");
        assert_eq!(back.last_session_id, "s1");
        assert_eq!(back.folder.as_deref(), Some("/w"));
        assert_eq!(back.command_stats.get("/help"), Some(&3));
        assert_eq!(back.history, vec!["上一句".to_string()]);
        assert_eq!(back.theme, "tokyo");

        // 旧文件缺字段 / 空对象：回落默认，不 panic
        let partial: super::TuiState =
            serde_json::from_str("{\"theme\":\"fresh\"}").expect("缺字段用默认值补齐");
        assert_eq!(partial.theme, "fresh");
        assert!(partial.last_session_id.is_empty());
        assert!(partial.folder.is_none());
    }

    // ─── /model 的清单以 daemon 此刻的为准 ─────────────────────

    /// 打开 /model：第一帧用缓存（浮层立刻有东西），同时后台拉一次 agent.model.list
    #[tokio::test]
    async fn opening_the_model_picker_shows_the_cache_and_requests_a_fresh_list() {
        let mut app = test_app().await;
        app.drain_backend_commands();
        app.open_model_picker();
        assert!(app.picker.open, "浮层照常打开，第一帧是缓存");
        assert!(!app.agent.models.is_empty(), "前提：缓存里有模型");
        let commands = app.drain_backend_commands();
        assert!(
            commands
                .iter()
                .any(|c| matches!(c.command, BackendCommand::ListModels)),
            "打开时要向 daemon 重新拉清单"
        );
    }

    /// 清单刷新到达时保住高亮：原来选中的模型还在就还选它，不在就退到当前视角
    /// 的模型（同一条解析：全名直接对条目，裸名只在清单里恰好一条对得上时
    /// 算数），再不行第一项——用户正在移动的高亮不能被重置到 0
    #[tokio::test]
    async fn a_refreshed_model_list_keeps_the_highlighted_model() {
        let mut app = test_app().await;
        app.agent.models = vec![
            entry("GLM/glm-4.6"),
            entry("GLM/glm-5.3"),
            entry("qwen/qwen4"),
        ];
        app.env.model = "glm-5.3".into();
        app.open_model_picker();
        assert_eq!(app.picker.selected, 1, "打开时按模型部分对上当前模型");
        app.picker.selected = 2;
        // 顺序变了但 qwen/qwen4 还在：高亮跟着它走
        app.apply_model_list(Ok(vec![
            entry("qwen/qwen4"),
            entry("GLM/glm-4.6"),
            entry("GLM/glm-5.3"),
        ]));
        assert_eq!(app.picker.selected, 0, "高亮跟着原选中的 qwen/qwen4");
        // 原选中的没了：退到当前视角的模型 glm-5.3（清单里是 GLM/glm-5.3）
        app.apply_model_list(Ok(vec![entry("GLM/glm-4.6"), entry("GLM/glm-5.3")]));
        assert_eq!(app.picker.selected, 1, "退到当前视角的模型");
        // 当前模型也没了：第一项
        app.apply_model_list(Ok(vec![entry("qwen/qwen4"), entry("qwen/qwen3")]));
        assert_eq!(app.picker.selected, 0, "再不行第一项");
        assert_eq!(
            app.agent.models,
            vec![entry("qwen/qwen4"), entry("qwen/qwen3")],
            "缓存以 daemon 的清单为准"
        );
    }

    /// 清单刷新后高亮落到了别的模型上：给上一行挑的待生效档跟着作废；高亮没
    /// 换行就留着——用户刚挑的那一档不能悄悄丢掉
    #[tokio::test]
    async fn a_refreshed_list_drops_the_pending_thinking_only_when_the_highlight_moves() {
        let mut app = test_app().await;
        app.agent.models = vec![entry("a/a-model"), entry("b/b-model")];
        app.env.model = "a-model".into();
        app.open_model_picker();
        app.picker.pending_thinking = Some(ThinkingLevelView::High);

        // 同一行还在（顺序变了）：高亮跟着条目走，挑好的档还在
        app.apply_model_list(Ok(vec![entry("b/b-model"), entry("a/a-model")]));
        assert_eq!(app.picker.selected, 1, "高亮跟着 a/a-model");
        assert_eq!(
            app.picker.pending_thinking,
            Some(ThinkingLevelView::High),
            "高亮没换行：挑好的档留着"
        );

        // 原来那一行没了：高亮退到当前模型之外的另一条，挑好的档作废
        app.apply_model_list(Ok(vec![entry("c/c-model")]));
        assert_eq!(
            app.picker.pending_thinking, None,
            "换行了：挑好的档不跟过去"
        );
    }

    /// env.model 落的是配置写法：全目录只有这一家声明这个模型名时是裸模型名
    /// （header 芯片不必挂端点前缀），发回 daemon 的是清单条目全名
    #[tokio::test]
    async fn a_model_declared_by_one_endpoint_is_written_bare_into_env_model() {
        let (mut app, _daemon) = test_app_with_daemon().await;
        app.drain_backend_commands();
        app.request_session_model("test/test".into(), None);
        let mut bus = CommandBus::spawn(app.agent.client.clone());
        for envelope in app.drain_backend_commands() {
            bus.send(envelope).expect("总线刚起跑，send 不会失败");
        }
        let result = bus.test_result().await.expect("后台结果");
        app.apply_backend_result(result);

        assert_eq!(app.env.model, "test", "env.model 只留模型名，不带端点前缀");
    }

    /// 同名模型声明在两个端点上：配置写法是全名，浮层打开时高亮落在那一家的
    /// 条目上、当前标记也只有它一条——按模型部分比会把两条都当成当前
    #[tokio::test]
    async fn a_model_shared_by_two_endpoints_points_at_its_own_entry() {
        let mut app = test_app().await;
        app.agent.models = vec![entry("gateway/deepseek-v4"), entry("official/deepseek-v4")];
        app.env.model = "official/deepseek-v4".into();

        app.open_model_picker();

        assert_eq!(app.picker.selected, 1, "高亮落在 official 那一家的条目上");
        assert_eq!(
            app.current_model_index(),
            Some(1),
            "当前项只有 official 一条: {:?}",
            app.agent.models
        );

        // 裸名两家都在声明：指不到任何一家，不能随手挑一条，也不该两条都算当前
        app.env.model = "deepseek-v4".into();
        assert_eq!(app.current_model_index(), None, "歧义裸名指不到具体哪一家");
    }

    /// 同名模型两家声明时配置里存全名（与内核 model_reference 同一条规则）：
    /// 落成裸名就分不清换的是哪一家
    #[tokio::test]
    async fn a_model_shared_by_two_endpoints_is_written_with_its_endpoint() {
        let mut app = test_app().await;
        app.agent.models = vec![entry("gateway/deepseek-v4"), entry("official/deepseek-v4")];

        assert_eq!(
            app.model_reference("gateway/deepseek-v4"),
            "gateway/deepseek-v4",
            "两家声明同名：配置写法是全名"
        );
        assert_eq!(
            app.model_reference("official/deepseek-v4"),
            "official/deepseek-v4",
            "另一家同样是全名"
        );
        app.agent.models = vec![entry("qwen/qwen4"), entry("GLM/glm-4.6")];
        assert_eq!(
            app.model_reference("qwen/qwen4"),
            "qwen4",
            "全目录只有一家声明：写成裸模型名"
        );
    }

    /// daemon 说没有模型：关掉空浮层并说明，不留一个空列表让人猜
    #[tokio::test]
    async fn an_empty_fresh_list_closes_the_picker_and_says_why() {
        let mut app = test_app().await;
        app.open_model_picker();
        app.apply_model_list(Ok(Vec::new()));
        assert!(!app.picker.open, "空清单不开空浮层");
        assert!(
            app.agent.models.is_empty(),
            "缓存也清空——daemon 此刻就是没有模型"
        );
        assert!(
            app.main.chat.entries.iter().any(
                |e| matches!(e, ChatEntry::SystemInfo { text } if text.contains("没有可用模型"))
            ),
            "要说清为什么没开"
        );
    }

    /// 拉不到清单（离线）：缓存照旧、浮层照常开着并给一条 toast；缓存也是空的
    /// 话没有东西可显示，关掉浮层并说明原因
    #[tokio::test]
    async fn a_failed_list_refresh_keeps_the_cache_and_the_picker_open() {
        let mut app = test_app().await;
        app.open_model_picker();
        app.apply_model_list(Err("连接不可用".into()));
        assert!(app.picker.open, "有缓存就照常开着");
        assert!(!app.agent.models.is_empty(), "缓存不动");
        assert!(
            app.toast
                .as_ref()
                .is_some_and(|(text, _)| text.contains("连接不可用")),
            "失败要说，但不说成「没有模型」"
        );

        app.agent.models.clear();
        app.open_model_picker();
        app.apply_model_list(Err("连接不可用".into()));
        assert!(!app.picker.open, "缓存也是空的：关掉空浮层");
    }

    /// daemon 热重载后清单变了（手改 wem.json 加了端点）：打开 /model 先用缓存出
    /// 第一帧，后台拉回的清单到了浮层就换成新的——不必重启 TUI
    #[tokio::test]
    async fn model_picker_picks_up_the_daemons_new_list_without_a_restart() {
        let (mut app, daemon) = test_app_with_daemon().await;
        app.drain_backend_commands();
        let cached = app.agent.models.clone();
        assert!(!cached.is_empty(), "前提：启动时拉到过清单");
        let mut fresh = cached.clone();
        fresh.push(entry("new/model"));
        daemon.set_models(fresh.clone());

        app.open_model_picker();
        assert_eq!(app.agent.models, cached, "第一帧用的是缓存");
        // 真跑一遍后台命令：CommandBus → 内存 daemon → 结果回到 UI 线程
        let mut bus = CommandBus::spawn(app.agent.client.clone());
        for envelope in app.drain_backend_commands() {
            bus.send(envelope).expect("总线刚起跑，send 不会失败");
        }
        let result = bus.test_result().await.expect("后台结果");
        app.apply_backend_result(result);

        assert_eq!(app.agent.models, fresh, "清单以 daemon 此刻的为准");
        assert!(app.picker.open, "浮层仍开着，内容已更新");
    }
}
