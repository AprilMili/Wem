//! 外壳与固定控件：screen 是整屏布局与渲染顺序（ui::render 唯一入口），bands 是
//! 底部区块栈（每块自报高度，从底边往上堆），hints 是键位提示的单一来源（输入
//! 引导与各浮层底行共用）。

pub mod bands;
pub mod header;
pub mod hints;
pub mod input;
pub mod queue;
pub mod screen;
pub mod units;
