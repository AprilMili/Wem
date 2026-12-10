//! 基础原语：与具体画面无关的展示层工具——文本截断与格式化（text）、逻辑行 wrap
//! 成视觉行（layout，虚拟滚动与滚动指示共用）、6 套内置配色（theme）、鼠标选区
//!（selection，句柄挂在 app 的滚动状态上）。

pub mod layout;
pub mod selection;
pub mod text;
pub mod theme;
