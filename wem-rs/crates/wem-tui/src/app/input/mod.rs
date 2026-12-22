//! 输入状态机：InputState（主输入框：文本 / 光标 / 历史 / 命令补全）、EditBuffer
//!（单行编辑位：提问「其它」与配置表单字段共用）与显示宽度原语，提交前把
//! @图片路径 拆成附件引用。

mod edit_buffer;
mod image_refs;
mod input_state;

pub use edit_buffer::EditBuffer;
pub use image_refs::split_image_refs;
pub use input_state::{
    INPUT_FRAME_ROWS, InputState, byte_at_display_width, char_end_at, char_start_before,
    display_col, visual_row_of, wrap_rows,
};
