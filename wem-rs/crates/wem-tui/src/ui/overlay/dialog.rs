//! 浮层外框：清底 + 圆角 accent 边框 + 顶部「标题  tag」标题行。
//!
//! 模型 / 历史 / 回退 / 帮助与 /config 各页的边框与标题排版只此一份；各页
//! 的尺寸与矩形算法留在各自文件。

use ratatui::{
    Frame,
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Borders, Clear},
};

use crate::ui::base::theme;

/// 在 `area` 上清底并画浮层外框，返回 `(外框区域, 内容区)`。
/// `tag` 原样接在标题后（自带前导空格；空串 = 只有标题）
pub(crate) fn frame(
    f: &mut Frame,
    area: Rect,
    title: impl Into<String>,
    tag: &str,
) -> (Rect, Rect) {
    f.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(Style::default().fg(theme::accent()))
        .title(Line::from(vec![
            Span::raw(" "),
            Span::styled(
                title.into(),
                Style::default()
                    .fg(theme::accent())
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(tag.to_string(), Style::default().fg(theme::subtle())),
            Span::raw(" "),
        ]));
    let inner = block.inner(area);
    f.render_widget(block, area);
    (area, inner)
}
