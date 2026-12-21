//! EditBuffer — 单行文本的编辑位：文本 + 光标（字节偏移，恒在字符边界上）。
//!
//! 提问面板的「其它…」与配置表单的字段共用它：左右移动、中间插入、Home / End、
//! Backspace / Delete 都按字符走（char_start_before / char_end_at），中文不会被劈成
//! 半个，两处的手感因此一致。wrap_w 只为提问面板的多行显示服务（渲染层每帧回写；
//! 0 = 不折行），单行字段不管它。

use super::{
    byte_at_display_width, char_end_at, char_start_before, display_col, visual_row_of, wrap_rows,
};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditBuffer {
    pub text: String,
    /// 光标字节偏移（0..=text.len()，恒在字符边界）
    pub cursor: usize,
    /// 折行宽度（内容列数）；0 = 不折行（未渲染时退化单行）
    pub wrap_w: usize,
}

impl EditBuffer {
    pub fn new() -> Self {
        Self::default()
    }

    /// 光标处的显示列（自文本开头算，中文占 2 列）：单行字段开窗与落终端光标用
    pub fn cursor_col(&self) -> usize {
        display_col(&self.text, (0, self.text.len()), self.cursor)
    }

    /// 当前折行结果（wrap_w 为 0 时退化成单行）
    fn rows(&self) -> Vec<(usize, usize)> {
        wrap_rows(&self.text, self.wrap_w)
    }

    /// 折行分段（字节区间）——渲染逐段画、布局数行数，与编辑导航共用一份折行
    pub fn segments(&self) -> Vec<(usize, usize)> {
        self.rows()
    }

    /// 光标所在（段号，段内显示列）——渲染落真实光标用
    pub fn cursor_cell(&self) -> (usize, usize) {
        let rows = self.rows();
        let cur = visual_row_of(&rows, self.cursor);
        (cur, display_col(&self.text, rows[cur], self.cursor))
    }

    /// 在光标处插入一个字符，光标移到其后
    pub fn insert_char(&mut self, c: char) {
        self.text.insert(self.cursor, c);
        self.cursor = char_end_at(&self.text, self.cursor);
    }

    /// 在光标处插入一段文本（粘贴），光标停在插入的内容之后
    pub fn insert_str(&mut self, text: &str) {
        self.text.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    /// 左移一个字符
    pub fn move_left(&mut self) {
        if self.cursor > 0 {
            self.cursor = char_start_before(&self.text, self.cursor);
        }
    }

    /// 右移一个字符
    pub fn move_right(&mut self) {
        if self.cursor < self.text.len() {
            self.cursor = char_end_at(&self.text, self.cursor);
        }
    }

    /// Home：当前视觉行行首（与主输入框的 move_home 同一语义）
    pub fn move_home(&mut self) {
        let rows = self.rows();
        let cur = visual_row_of(&rows, self.cursor);
        self.cursor = rows[cur].0;
    }

    /// End：当前视觉行行尾
    pub fn move_end(&mut self) {
        let rows = self.rows();
        let cur = visual_row_of(&rows, self.cursor);
        self.cursor = rows[cur].1;
    }

    /// 光标移到整段末尾（进入输入态时把焦点放到尾部——接着打字就是追加）
    pub fn move_to_end(&mut self) {
        self.cursor = self.text.len();
    }

    /// 上移一个视觉行（保持显示列，钳到行尾）；已在首视觉行返回 false
    pub fn move_up(&mut self) -> bool {
        let rows = self.rows();
        let cur = visual_row_of(&rows, self.cursor);
        if cur == 0 {
            return false;
        }
        let col = display_col(&self.text, rows[cur], self.cursor);
        let (start, end) = rows[cur - 1];
        self.cursor = byte_at_display_width(&self.text, start, end, col);
        true
    }

    /// 下移一个视觉行（保持显示列，钳到行尾）；已在末视觉行返回 false
    pub fn move_down(&mut self) -> bool {
        let rows = self.rows();
        let cur = visual_row_of(&rows, self.cursor);
        if cur + 1 >= rows.len() {
            return false;
        }
        let col = display_col(&self.text, rows[cur], self.cursor);
        let (start, end) = rows[cur + 1];
        self.cursor = byte_at_display_width(&self.text, start, end, col);
        true
    }

    /// Backspace：删光标前一个字符（已在行首无操作）
    pub fn backspace(&mut self) {
        if self.cursor > 0 {
            let prev = char_start_before(&self.text, self.cursor);
            self.text.replace_range(prev..self.cursor, "");
            self.cursor = prev;
        }
    }

    /// Delete：删光标处字符（已在行尾无操作）
    pub fn delete(&mut self) {
        if self.cursor < self.text.len() {
            let next = char_end_at(&self.text, self.cursor);
            self.text.replace_range(self.cursor..next, "");
        }
    }

    /// 清空整段（Ctrl+U），光标回到行首
    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
    }

    /// 是否为空（空白也算空——空答案不该提交）
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }
}

impl From<String> for EditBuffer {
    /// 光标置尾：接着打字就是追加
    fn from(text: String) -> Self {
        Self {
            cursor: text.len(),
            text,
            wrap_w: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 以文本建（光标置尾），便于测试
    fn buf(text: &str, wrap_w: usize) -> EditBuffer {
        let mut b = EditBuffer::from(text.to_string());
        b.wrap_w = wrap_w;
        b
    }

    /// 以现成的文本建编辑位：光标落在末尾（进编辑态接着打就是追加），折行不开
    #[test]
    fn from_string_places_the_cursor_at_the_end() {
        let b = EditBuffer::from("abc".to_string());
        assert_eq!((b.text.as_str(), b.cursor, b.wrap_w), ("abc", 3, 0));
    }

    /// 中间插入 / 左右移 / Home / End / Backspace / Delete 都按字符走
    #[test]
    fn left_right_home_end_backspace_and_delete_edit_at_the_caret() {
        let mut b = buf("abc", 0);
        assert_eq!(b.cursor, 3, "建时光标在尾");
        b.move_left();
        b.move_left();
        assert_eq!(b.cursor, 1);
        b.insert_char('X'); // 光标处插入
        assert_eq!(b.text, "aXbc");
        assert_eq!(b.cursor, 2);
        b.delete(); // 删光标处 'b'
        assert_eq!(b.text, "aXc");
        b.backspace(); // 删光标前 'X'
        assert_eq!(b.text, "ac");
        assert_eq!(b.cursor, 1);
        b.move_home();
        assert_eq!(b.cursor, 0);
        b.move_end();
        assert_eq!(b.cursor, 2);
        b.backspace();
        b.backspace();
        assert_eq!(b.text, "");
        b.backspace(); // 空文本再退格无操作
        assert_eq!(b.text, "");
    }

    /// 中文按字符移动 / 删除，绝不切进多字节（切割会 panic）
    #[test]
    fn never_splits_multibyte_characters() {
        let mut b = buf("你好世界", 0);
        b.move_left();
        assert_eq!(b.cursor, "你好世".len(), "左移到「界」前，落在字符边界");
        b.backspace();
        assert_eq!(b.text, "你好界", "退格删掉「世」");
        b.move_home();
        b.delete();
        assert_eq!(b.text, "好界", "Delete 删「你」");
        b.insert_char('中');
        assert_eq!(b.text, "中好界");
    }

    /// 折行下的上下移：按视觉行保持显示列，到边界不越界
    #[test]
    fn vertical_moves_cross_wrapped_rows() {
        let mut b = buf("abcdefgh", 4); // 折成 [0,4) 与 [4,8)
        b.cursor = 6; // 第 2 视觉行、行内第 2 显示列
        assert!(b.move_up());
        assert_eq!(b.cursor, 2, "上移到上一视觉行的同一显示列");
        assert!(b.move_down());
        assert_eq!(b.cursor, 6, "下移回原列");
        b.cursor = 8;
        assert!(!b.move_down(), "末视觉行再下移返回 false");
        b.cursor = 1;
        assert!(!b.move_up(), "首视觉行再上移返回 false");
    }

    /// 粘贴落在光标处（不是追加到末尾），光标停在贴进来的内容之后
    #[test]
    fn insert_str_splices_at_the_cursor_and_leaves_it_after_the_pasted_text() {
        let mut b = buf("ab", 0);
        b.cursor = 1;
        b.insert_str("中文");
        assert_eq!((b.text.as_str(), b.cursor), ("a中文b", 1 + "中文".len()));
    }

    /// 清空把光标一并送回行首
    #[test]
    fn clear_empties_the_text_and_resets_the_cursor() {
        let mut b = buf("hello", 0);
        b.clear();
        assert_eq!((b.text.as_str(), b.cursor), ("", 0));
    }

    /// 光标列按显示宽度算：中文一字两列
    #[test]
    fn cursor_col_counts_display_width() {
        let mut b = buf("你好ab", 0);
        b.move_left();
        b.move_left();
        assert_eq!(b.cursor_col(), 4, "停在 a 之前：两个汉字 4 列");
        b.move_left();
        assert_eq!(b.cursor_col(), 2, "停在好之前");
    }

    /// 空白即空答案（提交时不该收下一个「其它」）
    #[test]
    fn blank_text_counts_as_no_answer() {
        assert!(buf("", 0).is_blank());
        assert!(buf("   ", 0).is_blank());
        assert!(!buf("x", 0).is_blank());
    }
}
