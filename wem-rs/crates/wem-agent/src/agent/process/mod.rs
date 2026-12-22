//! Process — 起进程的手艺：后台命令的执行器
//!
//! 框架（wem-agent-core 的 background）管登记、终态、通知、输出预算与交接；
//! 这里只回答「这条命令怎么起、怎么停」：解释器与命令拼装在 process_commands，
//! 终端流清洗在 terminal，进程句柄与监视循环在 executor。
//!
//! 停一条后台命令杀的是解释器本身（child.start_kill），不是它派生的孙进程：
//! 孙进程攥着管道写端时由落定后的限时排空收尾（见 executor 的 PIPE_DRAIN_TIMEOUT）。

mod executor;
mod output_store;
pub(crate) mod process_commands;
pub(crate) mod terminal;

pub use executor::{ProcessExecutor, ProcessPayload, ProcessTask, output_path_for};
pub use output_store::FileOutputStore;
pub use process_commands::ShellBackend;
pub use terminal::TerminalCleaner;
