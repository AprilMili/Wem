//! 自建鼠标文本选择：对话视图（句柄挂在 ScrollState 上）与整块页面（PageSelection）
//! 共用一套锚点 / 高亮 / 提取。
//!
//! 选区锚定绝对视觉行（聊天内容中的行索引）+ 列（相对聊天区 x），
//! 而非终端 cell —— 这样虚拟滚动时选区跟随内容（不随 ratatui buffer 重建错位）。
//! apply_highlight/extract_text 按当前 scroll 把绝对行映射回窗口内的 buffer cell。

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::text::Line;

use crate::ui::base::theme;

/// 选区状态：anchor（按下）+ focus（拖拽），均为 (绝对视觉行, 列相对聊天区 x)。
///
/// 句柄挂在 app 的 ScrollState 上（每个对话视图一份，跨帧存活），类型定义在这里
/// 因为它只服务本文件的绘制——app 持有的渲染缓存类型与其绘制逻辑同处，
/// 是有意的安排（见 lib.rs 的分层说明）
#[derive(Default, Clone)]
pub struct SelectionState {
    pub anchor: Option<(usize, u16)>,
    pub focus: Option<(usize, u16)>,
    pub is_dragging: bool,
}

impl SelectionState {
    pub fn start(&mut self, abs_row: usize, col: u16) {
        self.anchor = Some((abs_row, col));
        self.focus = None;
        self.is_dragging = true;
    }

    pub fn update(&mut self, abs_row: usize, col: u16) {
        if !self.is_dragging {
            return;
        }
        // 首次拖动落在 anchor 同位视为未拖（避免单击变 1 cell 选区）
        if self.focus.is_none() && self.anchor == Some((abs_row, col)) {
            return;
        }
        self.focus = Some((abs_row, col));
    }

    pub fn finish(&mut self) {
        self.is_dragging = false;
    }

    /// 选区锚定的是绝对视觉行：数据源在已建区上方补进 rows 行后，原来那一行
    /// 整体后移 rows 行，选区一起平移才还指着同一内容、复制到同一段字
    pub fn shift_rows(&mut self, rows: usize) {
        for end in [&mut self.anchor, &mut self.focus] {
            if let Some((row, col)) = *end {
                *end = Some((row + rows, col));
            }
        }
    }

    /// 清空选区（单击展开折叠时调用，避免残留选区干扰后续判定）
    pub fn clear(&mut self) {
        self.anchor = None;
        self.focus = None;
        self.is_dragging = false;
    }

    /// 归一化边界（start ≤ end，先 row 后 col）
    pub fn bounds(&self) -> Option<((usize, u16), (usize, u16))> {
        let a = self.anchor?;
        let b = self.focus?;
        let ord = (a.0, a.1).cmp(&(b.0, b.1));
        if ord != std::cmp::Ordering::Greater {
            Some((a, b))
        } else {
            Some((b, a))
        }
    }

    pub fn has_selection(&self) -> bool {
        self.anchor.is_some() && self.focus.is_some()
    }
}

/// 终端格 → (绝对视觉行, 列相对区域)；区域外返回 None。
/// 对话视图（区域是对话区、滚动量是 offset）与整块页面（都是页面自己的）共用这一个换算
pub fn cell_pos(area: Rect, scroll: usize, col: u16, row: u16) -> Option<(usize, u16)> {
    if row < area.y || row >= area.bottom() || col < area.x || col >= area.right() {
        return None;
    }
    Some((scroll + (row - area.y) as usize, col - area.x))
}

/// 反色高亮：选区绝对视觉行落在当前窗口 [scroll, scroll+visible) 内的，
/// 映射到 buffer cell 反色。窗口外的选区行不高亮（滚动后仍保留选区数据）。
pub fn apply_highlight(buffer: &mut Buffer, sel: &SelectionState, scroll: usize, area: Rect) {
    // 布局退化路径（终端极矮时 chat_area 高 0）不得进入算术。
    // 否则 usize 下溢 panic
    if area.height == 0 || area.width == 0 {
        return;
    }
    let Some(((sr, sc), (er, ec))) = sel.bounds() else {
        return;
    };
    let visible = area.height as usize;
    let w = area.width;
    // 直接算选区与窗口的交集（大段选中时跳过窗外行的空转比较）
    let first = sr.max(scroll);
    let last = er.min(scroll + visible - 1);
    for abs in first..=last {
        let screen_row = area.y + (abs - scroll) as u16;
        let c_start = area.x + if abs == sr { sc } else { 0 };
        let c_end = area.x
            + if abs == er {
                ec.min(w.saturating_sub(1))
            } else {
                w.saturating_sub(1)
            };
        for col in c_start..=c_end {
            let cell = &mut buffer[(col, screen_row)];
            // 固定底色（对标 Claude Code 的 selectionBg），保留原来的字色。
            // 试过 fg/bg 互换的反色，观感太冲，改回底色
            cell.bg = theme::select_bg();
        }
    }
}

/// 提取选区文本（从完整视觉行数据源提取，不受滚动窗口限制）。
///
/// 选区锚定绝对视觉行 + 相对聊天区列；能选到的行都上过屏，上过屏的块在
/// 数据源里都建过，窗口外的选中行同样能提取（buffer 只含可见行，故改用数据源）。
pub fn extract_text(lines: &[Line], sel: &SelectionState) -> String {
    let Some(((sr, sc), (er, ec))) = sel.bounds() else {
        return String::new();
    };
    let mut out = String::new();
    let mut first = true;
    for abs in sr..=er {
        if !first {
            out.push('\n');
        }
        first = false;
        let line = lines.get(abs).map(|l| l.to_string()).unwrap_or_default();
        // 选中列区间：首行从 sc、末行到 ec（含 ec 那一格——高亮是闭区间
        // ..=ec，抠文本若把 ec 当开区间的端点，屏幕上选中的最后一格就
        // 复制不到，正好少一个字符），中间行全取
        let col_start = if abs == sr { sc as usize } else { 0 };
        let col_end = if abs == er {
            ec as usize + 1
        } else {
            usize::MAX
        };
        out.push_str(slice_by_width(&line, col_start, col_end).trim_end());
    }
    out
}

/// 按显示宽度切片：取 [start_col, end_col) 内的字符（CJK/emoji 显示宽度 2 计）。
/// 视觉行的列坐标即显示宽度坐标（与 buffer cell 对齐）。
fn slice_by_width(s: &str, start_col: usize, end_col: usize) -> String {
    if start_col == 0 && end_col == usize::MAX {
        return s.to_string();
    }
    let mut out = String::new();
    let mut w = 0usize;
    for c in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        // 字符占显示区间 [w, w+cw)，与选中区间有重叠才保留
        if w + cw > start_col && w < end_col {
            out.push(c);
        }
        w += cw;
    }
    out
}

/// 整块页面（浮层、上下文页）的选区：页面每帧把自己画出的行连同所在区域交给
/// show，手势、高亮、提取都在这一份上——复制到的就是屏幕上看到的。
///
/// 与对话视图的选区（ScrollState）分开住：那边的行是懒建的缓存、按滚动偏移映射；
/// 这边的行就是上一帧画出去的那一份，不用再重建
#[derive(Default)]
pub struct PageSelection {
    /// 手势状态：锚点与焦点都是「绝对视觉行 + 列相对内容区」
    pub selection: SelectionState,
    /// 页面外框（带边框的整块）：回执画在它的顶行，
    /// 前提是它盖住了输入框的标题格（见 screen::page_top_layer）
    frame: Rect,
    /// 内容区（外框里面画行的这一块）：选区行列换算的基准
    area: Rect,
    /// 滚动量是页面自己的：上下文页按行滚，浮层为 0
    scroll: usize,
    lines: Vec<Line<'static>>,
    /// 松手时提取出的文本，run.rs 取走写剪贴板并给回执
    pub copied_text: Option<String>,
}

impl PageSelection {
    /// 每帧开头清掉上一帧的外框、内容区与行。
    /// 手势的落点只在登记过的页面上：上一帧没有任何页面画出来，残留的手势就没有
    /// 落点了，一并清掉——否则它会在下一张打开的页面上画出上一页的选区
    pub fn begin_frame(&mut self) {
        if self.frame == Rect::ZERO {
            self.selection.clear();
        }
        self.frame = Rect::ZERO;
        self.area = Rect::ZERO;
        self.scroll = 0;
        self.lines.clear();
    }

    /// 登记这一帧页面的外框与内容区，把内容区的行画出去
    pub fn show(
        &mut self,
        f: &mut Frame,
        frame: Rect,
        area: Rect,
        scroll: usize,
        lines: Vec<Line<'static>>,
    ) {
        self.frame = frame;
        self.area = area;
        self.scroll = scroll;
        for (row, line) in lines
            .iter()
            .skip(scroll)
            .enumerate()
            .take(area.height as usize)
        {
            f.buffer_mut()
                .set_line(area.x, area.y + row as u16, line, area.width);
        }
        self.lines = lines;
    }

    /// 页面外框
    pub fn frame(&self) -> Rect {
        self.frame
    }

    /// 页面顶行（外框的上边框，上下文页是页签行）：回执落它的右端
    pub fn top_row(&self) -> Rect {
        Rect {
            x: self.frame.x,
            y: self.frame.y,
            width: self.frame.width,
            height: 1,
        }
    }

    /// 页面内容区（边框里面的那一块）
    pub fn area(&self) -> Rect {
        self.area
    }

    pub fn press(&mut self, col: u16, row: u16) {
        if let Some((abs, crel)) = cell_pos(self.area, self.scroll, col, row) {
            self.selection.start(abs, crel);
        }
    }

    pub fn drag(&mut self, col: u16, row: u16) {
        if let Some((abs, crel)) = cell_pos(self.area, self.scroll, col, row) {
            self.selection.update(abs, crel);
        }
    }

    /// 松手：抬起那一格就是终点（终端会合并或漏发最后一条拖动事件），拖出了选区
    /// 就提取文本交给 run.rs，随即清掉选区——复制即消费，留着的选区会让下一次
    /// 普通点击被当成「还在拖」
    pub fn release(&mut self, col: u16, row: u16) {
        if !self.selection.is_dragging {
            return;
        }
        self.drag(col, row);
        self.selection.finish();
        if self.selection.has_selection() {
            self.copied_text = Some(extract_text(&self.lines, &self.selection));
        }
        self.selection.clear();
    }

    /// 选区高亮铺在页面上
    pub fn paint(&self, buffer: &mut Buffer) {
        apply_highlight(buffer, &self.selection, self.scroll, self.area);
    }
}

/// 复制到系统剪贴板：优先 arboard 原生（跨平台，不依赖终端），失败 fallback OSC 52
pub fn osc52_copy(text: &str) -> std::io::Result<()> {
    if let Ok(mut cb) = arboard::Clipboard::new()
        && cb.set_text(text).is_ok()
    {
        return Ok(());
    }
    use base64::Engine as _;
    let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
    let seq = format!("\x1b]52;c;{}\x07", b64);
    use std::io::Write;
    let mut out = std::io::stdout();
    out.write_all(seq.as_bytes())?;
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> ratatui::text::Line<'static> {
        ratatui::text::Line::from(text.to_string())
    }

    /// 末列是闭区间：高亮画到光标那一格，抠文本也必须含那一格。
    /// 实拍症状是「复制总少一个字符」——end 当开区间就正好差这一格
    #[test]
    fn extract_includes_the_last_selected_cell() {
        let lines = vec![line("abcdef")];
        let mut sel = SelectionState::default();
        sel.start(0, 1);
        sel.update(0, 3);
        assert_eq!(extract_text(&lines, &sel), "bcd");
        // 单格选区同样含那一格（拖动守卫把同位拖动当未选中，这里直接给已归一的选区）
        let one = SelectionState {
            anchor: Some((0, 2)),
            focus: Some((0, 2)),
            is_dragging: false,
        };
        assert_eq!(extract_text(&lines, &one), "c");
    }

    /// 宽字符按显示宽度算列：末格是宽字符时也要整字取出
    #[test]
    fn extract_wide_chars_by_display_width() {
        let lines = vec![line("你好世界")];
        let sel = SelectionState {
            anchor: Some((0, 2)),
            focus: Some((0, 5)),
            is_dragging: false,
        };
        assert_eq!(extract_text(&lines, &sel), "好世");
    }

    #[test]
    fn selection_bounds_normalizes() {
        let mut s = SelectionState::default();
        s.start(5, 3);
        s.update(2, 1);
        let ((sr, sc), (er, ec)) = s.bounds().unwrap();
        assert_eq!((sr, sc), (2, 1));
        assert_eq!((er, ec), (5, 3));
    }

    #[test]
    fn selection_single_click_no_select() {
        let mut s = SelectionState::default();
        s.start(5, 5);
        s.update(5, 5); // 同位，视为未拖
        assert!(!s.has_selection()); // focus 未设
    }

    /// 数据源前插了新行（懒建在上方补了一块）：绝对行锚定的选区两端一起后移
    #[test]
    fn shift_rows_moves_both_ends_together() {
        let mut s = SelectionState::default();
        s.start(3, 2);
        s.update(5, 4);
        s.shift_rows(7);
        assert_eq!(s.bounds(), Some(((10, 2), (12, 4))));
    }

    fn draw_page(
        page: &mut PageSelection,
        scroll: usize,
        lines: Vec<Line<'static>>,
    ) -> ratatui::Terminal<ratatui::backend::TestBackend> {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(30, 8)).unwrap();
        terminal
            .draw(|f| {
                page.show(
                    f,
                    Rect::new(1, 0, 22, 6),
                    Rect::new(2, 1, 20, 4),
                    scroll,
                    lines,
                )
            })
            .unwrap();
        terminal
    }

    /// 页面选区：按下 / 拖动 / 抬起之后复制的是登记的行里选中的那段；复制即消费选区
    #[test]
    fn page_release_copies_the_selected_text_from_the_recorded_lines() {
        let mut page = PageSelection::default();
        let terminal = draw_page(&mut page, 0, vec![line("hello world"), line("第二行 text")]);
        assert_eq!(
            terminal.backend().buffer()[(2, 1)].symbol(),
            "h",
            "登记的行画在区域起点"
        );

        page.press(3, 1);
        page.drag(7, 1);
        page.release(7, 1);
        assert_eq!(
            page.copied_text.as_deref(),
            Some("ello"),
            "选区闭区间 [1, 5]，尾空白已去：ello"
        );
        assert!(!page.selection.has_selection(), "复制即消费选区");
    }

    /// 按下一格就抬起不算选区：什么都不复制
    #[test]
    fn page_click_without_drag_copies_nothing() {
        let mut page = PageSelection::default();
        let _ = draw_page(&mut page, 0, vec![line("hello world")]);
        page.press(3, 1);
        page.release(3, 1);
        assert_eq!(page.copied_text, None);
        assert!(!page.selection.is_dragging, "手势结束");
    }

    /// 区域外的按下与抬出不归页面：不建选区、不复制
    #[test]
    fn page_ignores_gestures_outside_its_area() {
        let mut page = PageSelection::default();
        let _ = draw_page(&mut page, 0, vec![line("hello world")]);
        page.press(1, 1); // 区域左边框外
        page.release(5, 1);
        assert!(page.selection.anchor.is_none(), "区域外按下不建锚点");
        assert_eq!(page.copied_text, None);
    }

    /// 上下文页按行滚动：屏幕行加上滚动量才是内容行，复制到的是滚上来的那一行
    #[test]
    fn page_maps_screen_rows_through_its_scroll() {
        let mut page = PageSelection::default();
        let _ = draw_page(
            &mut page,
            4,
            (0..10).map(|i| line(&format!("row{i}"))).collect(),
        );
        page.press(2, 1);
        assert_eq!(page.selection.anchor, Some((4, 0)), "屏幕首行是内容第 4 行");
        page.drag(5, 1);
        page.release(5, 1);
        assert_eq!(page.copied_text.as_deref(), Some("row4"));
    }

    /// 页面在拖选途中关掉：关页那一帧没有登记，下一帧开头残留的手势被清掉，
    /// 它不会画到下一张打开的页面上
    #[test]
    fn begin_frame_drops_a_gesture_whose_page_drew_nothing_last_frame() {
        let mut page = PageSelection::default();
        let _ = draw_page(&mut page, 0, vec![line("hello world")]);
        page.press(3, 1);
        page.drag(7, 1);
        // 关页那一帧的开头：上一帧有登记，手势留着；这一帧没有人 show
        page.begin_frame();
        // 下一帧开头：上一帧没有登记
        page.begin_frame();
        assert!(page.selection.anchor.is_none(), "手势没有落点，作废");
    }

    /// 页面每帧都登记：拖动期间的帧不丢锚点
    #[test]
    fn begin_frame_keeps_a_gesture_while_the_page_keeps_drawing() {
        let mut page = PageSelection::default();
        let _ = draw_page(&mut page, 0, vec![line("hello world")]);
        page.press(3, 1);
        page.begin_frame();
        let _ = draw_page(&mut page, 0, vec![line("hello world")]);
        page.begin_frame();
        assert_eq!(page.selection.anchor, Some((0, 1)), "锚点还在");
    }
}
