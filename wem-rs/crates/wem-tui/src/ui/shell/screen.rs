//! Screen — 整屏布局与渲染顺序（ui 层唯一入口）
//!
//! 布局职责划分（对标 Claude Code / CodeWhale）：
//!   顶部 1 行 → Header：你在哪 — wem + model + context%
//!   中间     → Chat：对话条目 + 流式文本 + 选区
//!   底部托盘 → 提问面板 / 排队区 / 输入框 / 执行单元条
//!
//! 底部托盘的每一块自报高度，交给 bands::stack 从底边往上堆叠（清单顺序即
//! 「从上到下」的显示顺序）——不逐块手算 Rect。与 layout.rs 的分工：那边管
//! 「行级」（逻辑行 wrap 成视觉行），这边管「屏级」（终端怎么切块 + 渲染顺序 +
//! 浮层叠加）。配色统一走 theme。

use ratatui::{
    Frame,
    layout::{Alignment, Position, Rect},
    widgets::Paragraph,
};

use crate::app::input::INPUT_FRAME_ROWS;
use crate::app::{App, ObserveTarget};
use crate::ui::base::selection;
use crate::ui::chat;
use crate::ui::chat::full_visual_of;
use crate::ui::chat::observe;
use crate::ui::overlay::approval;
use crate::ui::overlay::context_view;
use crate::ui::overlay::picker;
use crate::ui::overlay::question;
use crate::ui::shell::bands;
use crate::ui::shell::header;
use crate::ui::shell::input;
use crate::ui::shell::queue;
use crate::ui::shell::units;

/// Header 高度（1 行：猫图标 + 核心状态）
pub const HEADER_H: u16 = 1;

/// 执行单元条高度：固定两行（第一行 agent、第二行任务）。高度不随内容变化——
/// 任务出现/结束让条长高变矮，会把输入框整块上推下拉，打字时画面抖动；
/// 没有任务时第二行留空
const UNITS_H: u16 = 2;

/// 底部托盘的四块。字段即区块：按字符串名回查的话名字有两份、拼错是运行期
/// panic，拼错字段名是编译错误
struct Tray {
    queue: Rect,
    panel: Rect,
    input: Rect,
    units: Rect,
}

impl Tray {
    /// 入参是四块的自报高度，顺序固定 queue → panel → input → units（与
    /// bands::stack 的「从上到下」清单一致）。区块名只作 bands 的调试标签
    fn stack(area: Rect, heights: [u16; 4]) -> Self {
        let [queue_h, panel_h, input_h, units_h] = heights;
        let laid = bands::stack(
            area,
            &[
                ("queue", queue_h),
                ("panel", panel_h),
                ("input", input_h),
                ("units", units_h),
            ],
        );
        // bands::stack 对入参逐项返回（返回长度恒等于清单长度），四元解构不会
        // 失败；失败只可能是 bands 的契约变了，属编程错误而非运行期输入
        let [queue, panel, input, units] = laid.as_slice() else {
            unreachable!("bands::stack 对每个入参返回一块");
        };
        Self {
            queue: queue.area,
            panel: panel.area,
            input: input.area,
            units: units.area,
        }
    }
}

pub fn render(f: &mut Frame, app: &mut App) {
    render_frame(f, app);
    record_spinner_cells(f, app);
}

/// 记下这一帧 spinner 字形落在哪些格子（含格子样式）：动画帧只按这份名单重写
/// 那几格，不再整屏重排（见 run.rs 的动画帧分支）
fn record_spinner_cells(f: &mut Frame, app: &mut App) {
    let area = f.area();
    let buf = f.buffer_mut();
    app.spinner_cells.clear();
    for y in area.y..area.y + area.height {
        for x in area.x..area.x + area.width {
            let cell = &buf[(x, y)];
            if crate::ui::base::text::is_spinner(cell.symbol()) {
                app.spinner_cells.push((x, y, cell.clone()));
            }
        }
    }
}

fn render_frame(f: &mut Frame, app: &mut App) {
    let area = f.area();
    // 本帧光标落点由各视图写入（输入框 / 文档编辑器），这里先清空——
    // 没人写就是「本帧不给光标」。放在 landing 判断之前：启动页不写光标，
    // 先清可以避免把上一帧输入框的位置留给终端（光标与画面对不上）
    app.cursor_pos = None;
    // 整块页面的区域与行是每帧重登记的布局事实（见 PageSelection::begin_frame）
    app.page.begin_frame();
    if app.landing {
        picker::render_landing(f, app);
        return;
    }

    // 上下文是独立页面：直接绘制并返回，不为被完全遮住的对话区
    // 重复构建 Markdown、工具卡和滚动缓存。
    if app.context_view.open {
        context_view::render(f, &mut app.context_view, &mut app.page);
        if app.picker.open {
            picker::render(f, app);
        }
        if app.agent.pending_permission.is_some() {
            approval::render_approval_modal(f, app, area);
        }
        page_top_layer(f, app);
        return;
    }

    // 内容宽度（内容宽 = 终端宽 - 2：留 1 列行首缩进 + 1 列末尾缓冲）。这是
    // 唯一算它的地方——回写进 InputState，供输入框高度（本处）、渲染（ui::input）
    // 与 ↑/↓ 的视觉行导航共用，三处口径保证一致
    // 圆角框占左右各 1 列，行首再留 1 个空格：可折行宽度 = 终端宽 − 3
    app.input.wrap_width = area.width.saturating_sub(3) as usize;
    // 输入区高度随内容视觉行数自适应（+ 上下两条横线，max 终端的 1/4）。
    // 按视觉行而非逻辑行：一行很长的文本软换行后要占多行，高度得跟着长。
    // 否则折下去的部分被裁掉
    let input_h = (app.input.visual_rows().len() as u16 + INPUT_FRAME_ROWS)
        .min(area.height / 4)
        .max(3);

    // 审批挂起时输入区固定 3 行（两条横线 + 等待提示）。判据是数据（审批
    // 上下文在不在）——与 App::modal 同一份事实，phase 不参与布局
    let input_h = if app.agent.pending_permission.is_some() {
        3
    } else {
        input_h
    };

    // 提问面板：ask_user 等待作答时，底部托盘换成提问面板（贴在底部、不盖
    // 历史——对标 Claude Code）。它顶替输入框的位置，历史到面板顶部为止。
    // 面板存续跟着 ctx 走（含「已作答待发」阶段）——ctx 在则面板在
    let question_active = app.agent.pending_question.is_some();
    let panel_h: u16 = if question_active {
        // 传整块 area（含宽度）：面板高度随选项描述与「其它」自由文本的折行数
        // 变化，布局要看宽度
        question::height(app, area)
    } else {
        0
    };
    // 排队区：提问期间归零（面板顶替）
    let queue_h: u16 = if question_active {
        0
    } else {
        queue::height(app)
    };

    // 底部托盘 = 一份「从上到下」的自报高度清单，由 bands 从底边往上统一分配
    // （不逐块手算 Rect）。插拔一块只动这份清单；提问时输入框归零让位给面板
    let Tray {
        queue: queue_area,
        panel: panel_area,
        input: input_area,
        units: units_area,
    } = Tray::stack(
        area,
        [
            queue_h,
            panel_h,
            if question_active { 0 } else { input_h },
            UNITS_H,
        ],
    );
    let header_area = Rect {
        x: area.x,
        y: area.y,
        width: area.width,
        height: HEADER_H,
    };
    // 回写输入框区域：鼠标点击据此判断该聚焦输入还是让输入失焦（见 mouse_ops）
    app.input_area = input_area;
    // chat 底边 = 托盘最上面那个非空区块的顶边（历史照读到托盘为止）
    let chat_top = header_area.y + HEADER_H;
    let chat_bottom = if question_active {
        panel_area.y
    } else if queue_h > 0 {
        queue_area.y
    } else {
        input_area.y
    };
    let chat_area = Rect {
        x: area.x,
        y: chat_top,
        width: area.width,
        height: chat_bottom.saturating_sub(chat_top),
    };

    // ── 渲染顺序（从上到下）──

    header::render_header(f, header_area, app);
    // 执行单元条常驻（会话级状态）
    units::render(f, units_area, app);

    // 主区跟随观察目标：Main = 聊天流；子 agent / 任务 = 观察视图
    match app.units.observe {
        // chat 需回写滚动状态（auto_scroll 到底恢复 / offset clamp），故传 &mut
        ObserveTarget::Main => chat::render_in_area(f, app, chat_area),
        _ => observe::render(f, chat_area, app),
    }
    if question_active {
        // 提问中：底部只画提问面板（输入框让位，历史照读）
        question::render(f, panel_area, area.height, app);
    } else {
        if queue_h > 0 {
            queue::render(f, queue_area, app);
        }
        input::render(f, app, input_area);
    }
    // / 命令补全浮层（贴在输入框上方；输入可编辑且以 / 开头时显示——
    // 运行中也能用：回车执行的命令不该在看不见候选的情况下执行）
    if app.input_editable() && app.input.text.starts_with('/') {
        picker::render_commands(f, app, input_area);
    }

    // 浮层（会话选择 / 模型 / 帮助 / 配置）覆盖在最上层
    if app.picker.open {
        picker::render(f, app);
    }

    // 审批覆盖层：全屏卡片（覆盖在聊天区上方）。判据是审批上下文——
    // 与 App::modal / 输入框让位 / 面板提示同一份事实
    if app.agent.pending_permission.is_some() {
        approval::render_approval_modal(f, app, area);
    }

    // 选区高亮：跟随当前视图的滚动状态（主对话 / 子 agent 各一份 ChatView；
    // 后台任务视图是纯文本流，滚动与选区在 units.task_scrolls）。审批卡片
    // 显示时跳过
    if app.agent.pending_permission.is_none() {
        let scroll = match &app.units.observe {
            crate::app::ObserveTarget::Task(id) => app.units.task_scrolls.get(id),
            _ => app.active_view().map(|v| &v.scroll),
        };
        if let Some(scroll) = scroll {
            selection::apply_highlight(
                f.buffer_mut(),
                &scroll.selection,
                scroll.offset,
                scroll.chat_area,
            );
        }
    }
    // 待复制：从该视图的完整视觉行提取（低频操作，现场重建全量；
    // 跨窗口选中也能完整复制）
    let tick = app.tick_frame;
    if app.main.scroll.pending_copy {
        let w = app.main.scroll.chat_area.width as usize;
        let vis = full_visual_of(&mut app.main.chat, tick, w);
        app.main.scroll.copied_text =
            Some(selection::extract_text(&vis, &app.main.scroll.selection));
        app.main.scroll.pending_copy = false;
        // 复制即消费选区：留着的选区会让后面的 Ctrl+C 一直走「复制」分支，
        // 再也到不了中断（实拍「想打断，结果复制了一行」）
        app.main.scroll.selection.clear();
    }
    // 当前视图同理（主视图已在上面消费过，不会重复）
    if let Some(v) = app.active_view_mut()
        && v.scroll.pending_copy
    {
        let w = v.scroll.chat_area.width as usize;
        let vis = full_visual_of(&mut v.chat, tick, w);
        v.scroll.copied_text = Some(selection::extract_text(&vis, &v.scroll.selection));
        v.scroll.pending_copy = false;
        v.scroll.selection.clear();
    }
    // 任务视图：选中即复制——视觉行直接取自任务缓存（纯文本流，不需重建）
    if let crate::app::ObserveTarget::Task(id) = app.units.observe.clone()
        && let Some(state) = app.units.task_scrolls.get_mut(&id)
        && state.pending_copy
    {
        let vis = app.units.task_cache.visual().to_vec();
        state.copied_text = Some(selection::extract_text(&vis, &state.selection));
        state.pending_copy = false;
        state.selection.clear();
    }
    // 整块页面在最上层：它的选区高亮与回执都盖在对话选区高亮之上
    page_top_layer(f, app);

    // 光标落帧：唯一的落点写在这里（谁在收键盘谁负责写 app.cursor_pos）。
    // 终端侧的实际落位在 run.rs——同步更新块之外，见那里的说明
    if let Some(pos) = app.cursor_pos {
        f.set_cursor_position(pos);
    }
}

/// 整块页面之上还剩两样：页面自己的选区高亮，和本来挂在输入框上边框的回执。
/// 审批卡显示时不铺选区高亮（与对话区同一处理）
fn page_top_layer(f: &mut Frame, app: &mut App) {
    if !app.page_open() {
        return;
    }
    if app.agent.pending_permission.is_none() {
        app.page.paint(f.buffer_mut());
    }
    // 回执平时挂在输入框上边框的左端（Block 标题，左边框内侧一格）。
    // 输入框没画出来（提问面板顶替了它）时没有那份可看。
    // 画了的话，页面外框盖住了那一格才改画到页面顶行的右端：盖不住时输入框那份
    // 看得见，再画一份就是两处回执
    let input_title = Position::new(app.input_area.x + 1, app.input_area.y);
    let input_hidden = app.input_area.height == 0;
    if let Some((text, _)) = &app.toast
        && (input_hidden || app.page.frame().contains(input_title))
    {
        f.render_widget(
            Paragraph::new(input::toast_line(text)).alignment(Alignment::Right),
            app.page.top_row(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{AppPhase, ObserveTarget};
    use crate::tests::{CursorRecorder, find_text_cell, screen_row, test_app};

    /// 托盘四块按位置落到具名字段：贴底的永远是单元条，零高度的面板不占位。
    /// 这条盯住「高度清单顺序 = 字段顺序」这个契约
    #[test]
    fn tray_maps_band_heights_to_named_fields() {
        let area = Rect::new(0, 0, 80, 24);
        let tray = Tray::stack(area, [2, 0, 3, 1]);

        assert_eq!(tray.units.y + tray.units.height, 24, "单元条贴底");
        assert_eq!(
            tray.input.y + tray.input.height,
            tray.units.y,
            "输入框在条上"
        );
        assert_eq!(tray.panel.height, 0, "零高度区块不占位");
        assert_eq!(tray.panel.y, tray.queue.y + tray.queue.height);
        assert_eq!(tray.queue.y, 24 - 2 - 3 - 1, "队列在最上，其余从上往下");
    }

    /// 聚焦的输入框必须把光标交给终端——输入框有没有焦点，唯一的可见证据
    /// 就是它。用记录后端跑真实渲染管线：TestBackend 不记录光标指令，这一
    /// 条只有它能测
    #[tokio::test]
    async fn idle_chat_asks_terminal_for_cursor() {
        let mut app = test_app().await;
        app.input_focused = true;
        let mut terminal = ratatui::Terminal::new(CursorRecorder::new(80, 30)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let backend = terminal.backend();
        assert!(backend.visible(), "空闲时终端光标应可见");
        let pos = backend.show.expect("空闲时应给出光标位置");
        // 布局：header 1 + chat + 输入框 3 + 单元条 1
        assert!(pos.y >= 24, "光标应落在输入框行，实际 {pos:?}");
        assert_eq!(
            pos.x, 2,
            "空输入时光标在内容起始列（左边框 + 行首缩进）: {pos:?}"
        );
    }

    /// /config 铺满整屏、盖住了输入框的标题格：复制回执改画在页面外框的顶行，
    /// 拖出的选区高亮铺在页面之上——不然在 /config 里复制完看不到「已复制」
    #[tokio::test]
    async fn a_full_page_puts_the_copy_receipt_on_its_top_row_and_its_selection_on_top() {
        use crate::app::overlay::config_form::from_json;

        let mut app = test_app().await;
        app.picker.open(crate::app::OverlayKind::Config);
        app.config_form = from_json(&serde_json::json!({
            "endpoints": [{
                "id": "alpha", "name": "Alpha", "protocol": "chat",
                "base_url": "https://alpha.example", "api_key": "", "env_key": "",
                "models": []
            }]
        }));
        app.toast = Some(("已复制 1 行".into(), std::time::Instant::now()));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let top = app.page.top_row();
        let receipt = screen_row(buffer, top.y);
        let flat: String = receipt.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(flat.contains("已复制1行"), "回执落在页面顶行: {receipt}");
        let accent = crate::ui::base::theme::accent();
        assert!(
            (top.x..top.x + top.width).any(|x| buffer[(x, top.y)].style().bg == Some(accent)),
            "回执带着底色画在顶行: {receipt}"
        );
        let (col, row) = find_text_cell(buffer, "Alpha");

        // 页面上拖一段再画一帧：选区底色出现在页面的行上
        app.mouse_press(col, row);
        app.mouse_drag(col + 5, row);
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let select_bg = crate::ui::base::theme::select_bg();
        let painted = (col..col + 5).any(|x| buffer[(x, row)].style().bg == Some(select_bg));
        assert!(painted, "选区高亮要铺在页面之上");
    }

    /// 居中的小浮层盖不住输入框的标题格：回执留在输入框上边框，页面顶行不画第二份
    #[tokio::test]
    async fn a_centered_page_leaves_the_copy_receipt_on_the_input_border_it_does_not_cover() {
        let mut app = test_app().await;
        app.picker.open(crate::app::OverlayKind::Help);
        app.toast = Some(("已复制 1 行".into(), std::time::Instant::now()));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let buffer = terminal.backend().buffer();
        let accent = crate::ui::base::theme::accent();
        let input = app.input_area;
        assert!(
            (input.x..input.x + input.width)
                .any(|x| buffer[(x, input.y)].style().bg == Some(accent)),
            "输入框上边框那份还在: {}",
            screen_row(buffer, input.y)
        );
        let top = app.page.top_row();
        assert!(
            (top.x..top.x + top.width).all(|x| buffer[(x, top.y)].style().bg != Some(accent)),
            "页面顶行没有第二份: {}",
            screen_row(buffer, top.y)
        );
    }

    /// 页面在拖选途中关掉：手势没有落点了，下一张打开的页面上不能画出上一页的选区
    #[tokio::test]
    async fn a_gesture_left_on_a_closed_page_does_not_paint_on_the_next_page() {
        use crate::app::overlay::config_form::from_json;

        let mut app = test_app().await;
        app.picker.open(crate::app::OverlayKind::Config);
        app.config_form = from_json(&serde_json::json!({
            "endpoints": [{
                "id": "alpha", "name": "Alpha", "protocol": "chat",
                "base_url": "https://alpha.example", "api_key": "", "env_key": "",
                "models": []
            }]
        }));
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let (col, row) = find_text_cell(terminal.backend().buffer(), "Alpha");
        app.mouse_press(col, row);
        app.mouse_drag(col + 5, row);
        assert!(app.page.selection.has_selection(), "前提：页面上拖出了选区");

        // 按住鼠标时按 Esc 关掉页面：关页那一帧没有登记，抬键落不到页面上
        app.picker.close();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        app.mouse_release(col + 5, row);
        app.picker.open(crate::app::OverlayKind::Help);
        terminal.draw(|f| render(f, &mut app)).unwrap();

        assert!(app.page.selection.anchor.is_none(), "残留的手势被清掉");
        let buffer = terminal.backend().buffer();
        let select_bg = crate::ui::base::theme::select_bg();
        let inner = app.page.area();
        let painted = (inner.y..inner.bottom()).any(|y| {
            (inner.x..inner.right()).any(|x| buffer[(x, y)].style().bg == Some(select_bg))
        });
        assert!(!painted, "新页面上没有上一页的选区高亮");
    }

    /// 观察子 agent 时输入框照旧可编辑（输入发给它），聚焦时光标不能丢
    #[tokio::test]
    async fn observe_view_keeps_input_cursor() {
        let mut app = test_app().await;
        app.input_focused = true;
        app.units.set_observe(ObserveTarget::Sub("s1".into()));
        let mut terminal = ratatui::Terminal::new(CursorRecorder::new(80, 30)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert!(
            terminal.backend().visible(),
            "观察子 agent 时输入框仍有焦点"
        );
    }

    /// 复制一段选区后画面停在原处：往上翻看旧内容时视口之上留着没建的块，提取
    /// 文本的那一步若把所有块建齐，行索引整体下移——复制到的是更早的行，下一帧
    /// 视口也跳到更早的内容（实拍「复制时内容跳页」）
    #[tokio::test]
    async fn copying_a_selection_keeps_the_scrolled_view_on_the_same_content() {
        use crate::app::ChatEntry;

        let mut app = test_app().await;
        for i in 0..150 {
            app.main.chat.push_entry(ChatEntry::SystemInfo {
                text: format!("MARK{i:03} 行 {i}"),
            });
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        // 往上翻几屏、停掉贴底跟随：视口之上留着没建的块
        for _ in 0..10 {
            app.main.scroll.scroll_up(3);
            terminal.draw(|f| render(f, &mut app)).unwrap();
        }
        let ca = app.main.scroll.chat_area;
        assert!(!app.main.scroll.auto_follow, "前提：停在中途，不贴底");
        let built = app
            .main
            .chat
            .render
            .blocks
            .iter()
            .filter(|b| !b.key.revs.is_empty())
            .count();
        assert!(
            built < app.main.chat.render.regions.len(),
            "前提：视口之上还有没建的块: {built}/{}",
            app.main.chat.render.regions.len()
        );
        // 视口里第一行有字的行：用户正看着它，就在它上面拖选
        let row = (ca.y..ca.bottom())
            .find(|y| {
                !screen_row(terminal.backend().buffer(), *y)
                    .trim()
                    .is_empty()
            })
            .expect("对话区里应有正文行");
        let top_before = screen_row(terminal.backend().buffer(), row);

        app.mouse_press(ca.x + 1, row);
        app.mouse_drag(ca.x + 10, row);
        app.mouse_release(ca.x + 10, row);
        // 抬键那一帧消费 pending_copy（提取文本）；回执再触发一帧
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let copied = app
            .main
            .scroll
            .copied_text
            .clone()
            .expect("抬键后应产出复制文本");
        terminal.draw(|f| render(f, &mut app)).unwrap();

        let flat = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        assert!(
            flat(&top_before).contains(&flat(&copied)) && flat(&copied).contains("MARK"),
            "复制到的应是视口里选中的那段（带那一行的标记）: copied={copied:?} row={top_before:?}"
        );
        assert_eq!(
            screen_row(terminal.backend().buffer(), row),
            top_before,
            "复制之后视口停在原处，不跳到更早的内容"
        );
    }

    /// 拖选途中在已建区顶端滚轮触发上方补屏：补建的行插在数据源前面，选区
    /// 锚定的绝对行要一起平移——否则高亮跳到别的行，松手复制到的也是更早的内容
    #[tokio::test]
    async fn wheel_building_blocks_above_keeps_the_selection_on_its_rows() {
        use crate::app::App;
        use crate::app::ChatEntry;

        let mut app = test_app().await;
        for i in 0..150 {
            app.main.chat.push_entry(ChatEntry::SystemInfo {
                text: format!("MARK{i:03} 行 {i}"),
            });
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let ca = app.main.scroll.chat_area;
        let visible = ca.height as usize;
        let built_count = |app: &App| {
            app.main
                .chat
                .render
                .blocks
                .iter()
                .filter(|b| !b.key.revs.is_empty())
                .count()
        };
        // 滚轮上滚并渲染，直到停在「已建区顶端、再上滚 3 行就会触发上方补屏」
        loop {
            app.wheel_scroll(true);
            terminal.draw(|f| render(f, &mut app)).unwrap();
            assert!(
                built_count(&app) < app.main.chat.render.regions.len(),
                "前提：视口之上还有没建的块"
            );
            let off = app.main.scroll.offset;
            if off >= visible && off < visible + 3 {
                break;
            }
        }
        // 视口上部挑一行 MARK 行（下方留出 3 行，滚轮后它下移 3 行仍在区内）
        let row = (ca.y..ca.bottom().saturating_sub(3))
            .find(|y| screen_row(terminal.backend().buffer(), *y).contains("MARK"))
            .expect("视口里应有 MARK 行");
        let row_before = screen_row(terminal.backend().buffer(), row);

        app.mouse_press(ca.x + 1, row);
        app.mouse_drag(ca.x + 24, row);
        let anchor_before = app.main.scroll.selection.anchor.expect("按下后应有锚点");
        assert!(
            app.main.scroll.selection.has_selection(),
            "前提：拖出了选区"
        );

        let off_before = app.main.scroll.offset;
        let built_before = built_count(&app);
        app.wheel_scroll(true);
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let added = app.main.scroll.offset - (off_before - 3);
        assert!(added > 0, "前提：这一帧在上方补建了一屏块");
        assert!(built_count(&app) > built_before, "前提：块确实多建了");
        let anchor_after = app.main.scroll.selection.anchor.expect("锚点还在");
        assert_eq!(
            anchor_after.0,
            anchor_before.0 + added,
            "补建的行插在数据源前面：选区锚点要跟着平移"
        );

        // 选中的那一行随着滚轮下移 3 行，内容不变；高亮跟着它，不留在旧行号上
        let moved_row = row + 3;
        assert_eq!(
            screen_row(terminal.backend().buffer(), moved_row),
            row_before,
            "选中的那一行滚轮后仍应在屏幕上（只是下移 3 行）"
        );
        let select_bg = crate::ui::base::theme::select_bg();
        let buf = terminal.backend().buffer();
        assert!(
            (ca.x + 1..=ca.x + 24).any(|x| buf[(x, moved_row)].style().bg == Some(select_bg)),
            "选区高亮应画在选中那一行的新位置上"
        );

        app.mouse_release(ca.x + 24, moved_row);
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let copied = app
            .main
            .scroll
            .copied_text
            .clone()
            .expect("抬键后应产出复制文本");
        let flat = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
        assert!(
            flat(&row_before).contains(&flat(&copied)) && flat(&copied).contains("MARK"),
            "复制到的应是原来选中的那一行，不是补建出来的更早内容: copied={copied:?} row={row_before:?}"
        );
    }

    /// 动画帧只重写 spinner 那几格：整帧渲染要记下名单，且名单里的格子都是盲文点
    /// （run.rs 的动画分支据此跳整帧重排）
    #[tokio::test]
    async fn spinner_cells_are_recorded_for_animation_frames() {
        use crate::app::{ChatEntry, ToolCallStatus};

        let mut app = test_app().await;
        app.main.chat.push_entry(ChatEntry::ToolCard {
            id: "t-run".into(),
            name: "shell_exec".into(),
            args_summary: "cargo build".into(),
            status: ToolCallStatus::Running,
            result: None,
            summary: None,
            progress: None,
            started: std::time::Instant::now(),
            duration: None,
        });
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 30)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert!(
            !app.spinner_cells.is_empty(),
            "运行中的工具卡要留下 spinner 格子供动画帧重写"
        );
        for (x, y, cell) in &app.spinner_cells {
            assert!(
                crate::ui::base::text::is_spinner(cell.symbol()),
                "({x},{y}) 记进来的必须是 spinner 字形: {:?}",
                cell.symbol()
            );
        }
    }

    /// 观察任务时输入框只读（任务不是可对话实体）：不给光标，键也不进输入区
    #[tokio::test]
    async fn task_view_hides_input_cursor() {
        let mut app = test_app().await;
        app.input_focused = true;
        app.units.set_observe(ObserveTarget::Task("t1".into()));
        let mut terminal = ratatui::Terminal::new(CursorRecorder::new(80, 30)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert!(
            !terminal.backend().visible(),
            "任务视图只读，不该给输入光标"
        );
    }

    /// 默认失焦：不给出输入光标（光标是焦点的可见证据）；光标只在聚焦时给
    #[tokio::test]
    async fn blurred_input_hides_cursor() {
        let mut app = test_app().await;
        assert!(!app.input_focused, "默认应失焦启动");
        let mut terminal = ratatui::Terminal::new(CursorRecorder::new(80, 30)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert!(
            !terminal.backend().visible(),
            "失焦（默认态）不该给输入光标"
        );
    }

    /// 审批挂起时输入框不可编辑：此时终端光标应隐藏（按键归审批卡）。
    /// 挂起的事实源是审批上下文（App::modal 同一判据），phase 同步为之
    #[tokio::test]
    async fn approval_hides_input_cursor() {
        let mut app = test_app().await;
        app.phase = AppPhase::WaitingPermission;
        app.agent.pending_permission = Some(crate::app::PendingPermission::new(
            "shell_exec".into(),
            serde_json::json!({}),
            "需要确认".into(),
            wem_protocol::wire::agent::permission::DecisionReasonView::Default,
            vec![],
        ));
        let mut terminal = ratatui::Terminal::new(CursorRecorder::new(80, 30)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        assert!(!terminal.backend().visible(), "审批挂起时不该给输入光标");
    }

    /// 有内容时：光标落在键入位置（行首缩进之后、光标列处）
    #[tokio::test]
    async fn cursor_tracks_typed_column() {
        let mut app = test_app().await;
        app.input.text = "你好".into();
        app.input.cursor = app.input.text.len();
        let mut terminal = ratatui::Terminal::new(CursorRecorder::new(80, 30)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let pos = terminal.backend().show.expect("应给出光标位置");
        assert_eq!(
            pos.x,
            2 + 4,
            "两个汉字各占 2 列，光标在其后（左边框 + 行首缩进之后）: {pos:?}"
        );
    }

    /// 超长单行软换行：内容折到下一视觉行，光标跟随（不横向滚动）。
    /// 40 列终端 → 可折行宽度 37（圆角框左右各 1 列 + 行首缩进 1）：
    /// 50 个 ASCII 折成 37 + 13 两行，光标落在第 2 视觉行第 13 列
    #[tokio::test]
    async fn long_line_soft_wraps_and_cursor_follows() {
        let mut app = test_app().await;
        app.input.text = "a".repeat(50);
        app.input.cursor = app.input.text.len();
        let mut terminal = ratatui::Terminal::new(CursorRecorder::new(40, 30)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let pos = terminal.backend().show.expect("应给出光标位置");
        // 输入框 4 行（上横线 + 2 视觉行 + 下横线）压在单元条（固定 2 行，
        // y=28..30）上方 → 第 1 视觉行在 y=25、第 2 在 y=26；
        // 列 = 左边框 1 + 行首缩进 1 + 行内 13（50-37）
        assert_eq!(pos.y, 26, "光标应折到第 2 视觉行: {pos:?}");
        assert_eq!(pos.x, 2 + 13, "第 2 视觉行行内第 13 列: {pos:?}");
    }

    /// ask_user 提问面板贴在底部：历史行仍可见且在其上方（不盖住中间历史）
    #[tokio::test]
    async fn question_panel_sits_below_history() {
        use crate::app::ChatEntry;
        use crate::app::root::agent_comm::PendingQuestion;
        use wem_protocol::wire::agent::event::{QuestionOptionView, UserQuestionView};

        let mut app = test_app().await;
        app.main.chat.push_entry(ChatEntry::UserMessage {
            text: "HISTORY-ROW-MARKER".into(),
        });
        app.agent.pending_question = Some(PendingQuestion {
            questions: vec![UserQuestionView {
                id: "scope".into(),
                header: "范围".into(),
                question: "选哪个范围".into(),
                detail: None,
                options: vec![
                    QuestionOptionView {
                        label: "全部".into(),
                        description: String::new(),
                    },
                    QuestionOptionView {
                        label: "部分".into(),
                        description: String::new(),
                    },
                ],
                multi_select: false,
            }],
            current: 0,
            cursor: 0,
            selected: vec![Vec::new()],
            custom: vec![None],
            typing: false,
            auto_resolution_ms: None,
            auto_resolve_at: None,
            interacted: false,
            submitted: None,
            confirm_armed: false,
        });
        app.phase = AppPhase::WaitingQuestion;

        let backend = ratatui::backend::TestBackend::new(60, 24);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let buf = terminal.backend().buffer();
        // 逐行取文本（宽字符续格是空格，压平空白），定位两处文本所在行
        let rows: Vec<String> = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .filter(|s| !s.is_empty())
                    .collect::<String>()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
            })
            .collect();
        let hist = rows
            .iter()
            .position(|r| r.contains("HISTORY-ROW-MARKER"))
            .expect("历史行应仍可见（面板在底部，不盖历史）");
        let qrow = rows
            .iter()
            .position(|r| r.contains("选哪个范围"))
            .expect("提问问题应可见");
        // 选项也必须真渲染出来（曾因 render 用面板高度而非整屏高度算布局，
        // 选项也必须真渲染出来（render 若用面板高度而非整屏高度算布局，
        // 选项预算就被压成 0，只剩问题行）
        assert!(
            rows.iter().any(|r| r.contains("全部")),
            "选项 1 应可见: {rows:?}"
        );
        assert!(
            rows.iter().any(|r| r.contains("部分")),
            "选项 2 应可见: {rows:?}"
        );
        assert!(
            hist < qrow,
            "历史行在提问面板上方: hist={hist} question={qrow}"
        );
        assert!(qrow > buf.area.height as usize / 2, "提问面板应落在下半屏");
    }

    /// 「其它」自由文本输入态：真实终端光标落在光标所在位置（IME 预编辑窗口
    /// 的锚点——不给光标输入法就浮错位），且长文本软折行不被截断（刚敲的字在屏上）
    #[tokio::test]
    async fn question_free_text_cursor_and_wrap() {
        use crate::app::input::EditBuffer;
        use crate::app::root::agent_comm::PendingQuestion;
        use wem_protocol::wire::agent::event::{QuestionOptionView, UserQuestionView};

        let mut app = test_app().await;
        let mut free = EditBuffer::new();
        free.text = format!("{}END", "x".repeat(30));
        free.move_to_end();
        app.agent.pending_question = Some(PendingQuestion {
            questions: vec![UserQuestionView {
                id: "q".into(),
                header: "范围".into(),
                question: "选哪个".into(),
                detail: None,
                options: vec![
                    QuestionOptionView {
                        label: "全部".into(),
                        description: String::new(),
                    },
                    QuestionOptionView {
                        label: "部分".into(),
                        description: String::new(),
                    },
                ],
                multi_select: false,
            }],
            current: 0,
            cursor: 2, // 「其它」项（2 选项 → 下标 2）
            selected: vec![Vec::new()],
            custom: vec![Some(free)],
            typing: true,
            auto_resolution_ms: None,
            auto_resolve_at: None,
            interacted: true,
            submitted: None,
            confirm_armed: false,
        });
        app.phase = AppPhase::WaitingQuestion;

        // 光标：输入态给真实光标，落在下半屏的提问面板内
        let mut term = ratatui::Terminal::new(CursorRecorder::new(30, 24)).unwrap();
        term.draw(|f| render(f, &mut app)).unwrap();
        let backend = term.backend();
        assert!(backend.visible(), "输入态应给真实光标（IME 锚点）");
        let pos = backend.show.expect("输入态应给出光标位置");
        assert!(pos.y > 12, "光标落在下半屏的提问面板内: {pos:?}");

        // 内容：长文本折行后尾部可见（单行 truncate 会把末尾截掉）
        let mut term = ratatui::Terminal::new(ratatui::backend::TestBackend::new(30, 24)).unwrap();
        term.draw(|f| render(f, &mut app)).unwrap();
        let buf = term.backend().buffer();
        let rows: Vec<String> = (0..buf.area.height)
            .map(|y| {
                (0..buf.area.width)
                    .map(|x| buf[(x, y)].symbol())
                    .collect::<String>()
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect::<String>()
            })
            .collect();
        assert!(
            rows.iter().any(|r| r.contains("END")),
            "长自由文本折行后尾部应可见: {rows:?}"
        );
    }
}
