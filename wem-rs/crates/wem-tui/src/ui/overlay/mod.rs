//! 整块浮起的面：审批卡（风险来自服务端决策原因，客户端不猜）、提问面板
//!（ask_user 逐题选择，贴底不遮历史）、picker（会话选择 / 命令补全 / 模型 / 帮助 /
//! 历史 / 回退）、/config 表单（状态机在 app::overlay::config_form）、下一次 Step
//! 上下文的全屏观察页。

pub mod approval;
pub mod config_form;
pub mod context_view;
pub(crate) mod dialog;
pub mod picker;
pub mod question;
