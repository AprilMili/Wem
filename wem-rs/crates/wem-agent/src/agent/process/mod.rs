//! Process — 起进程的手艺：后台命令的执行器
//!
//! 框架（wem-agent-core 的 background）管登记、终态、通知、输出预算与交接；
//! 这里只回答「这条命令怎么起、怎么停」：解释器与命令拼装在 process_commands，
//! 终端流清洗在 terminal，进程句柄与监视循环在 executor。
//!
//! shortcut: 只杀解释器本身，孙进程由 PIPE_DRAIN_TIMEOUT 兜底；Windows 上要杀整棵树时上 Job Object

mod executor;
mod output_store;
pub(crate) mod process_commands;
pub(crate) mod terminal;

pub use executor::{ProcessExecutor, ProcessPayload, ProcessTask, output_path_for};
pub use output_store::FileOutputStore;
pub use process_commands::ShellBackend;
pub use terminal::TerminalCleaner;
