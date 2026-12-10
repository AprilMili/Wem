//! 键盘事件处理（impl App 扩展）：dispatch 先判「归谁」，而后 input / esc / observe /
//! question / landing / overlay 各管一摊键语义。
//!
//! 所有文件都是同一个模块里的 impl App 块。

mod dispatch;
mod esc;
mod input;
mod landing;
mod observe;
mod overlay;
mod question;
