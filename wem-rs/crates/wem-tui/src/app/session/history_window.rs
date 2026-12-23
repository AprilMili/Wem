//! 恢复会话时保留的完整消息集与可见窗口：先投影最近一段，用户滚到顶端再
//! 向前追加；同时负责把历史消息重建为 UI 条目。

use std::collections::HashMap;

use wem_protocol::ContentBlockView;
use wem_protocol::wire::agent::message::{MessageKind, MessageRole, MessageView};
use wem_protocol::wire::agent::session::SessionSnapshot;
use wem_protocol::wire::agent::snapshot::{AgentHistoryEntryView, AgentHistoryPageView};

use crate::app::{ChatEntry, ToolCallStatus, project_message};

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
    message.role() == MessageRole::User
        && message.kind().is(MessageKind::CONVERSATION)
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
        match msg.role() {
            MessageRole::Assistant => {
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
            MessageRole::User => {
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

#[cfg(test)]
mod tests {
    use super::{HistoryWindow, is_user_turn_start};
    use wem_protocol::wire::agent::message::MessageView;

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
}
