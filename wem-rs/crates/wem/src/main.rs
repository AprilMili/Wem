//! wem 二进制入口 — CLI 定义 + 命令分发
//!
//! 一个 exe 三个模式：默认是终端客户端（wem-tui 库），wem daemon 是服务
//! 模式（wem-daemon 库），wem run 是非交互执行。这个 crate 只把两个库装成
//! 一份可执行文件并分发命令，自身不含业务逻辑。
//!
//! 工作目录是文件夹的锚点（对齐 Codex -C/--cd）：会话归属、列表过滤、接续校验都基于它。

mod client;
mod env;
mod headless;
mod process;

use std::path::PathBuf;

use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "wem",
    version = wem_protocol::GIT_VERSION,
    about = "Wem — 终端客户端 + 常驻后台（daemon 子命令）"
)]
struct Args {
    /// 指定工作目录（文件夹锚点：会话归属/列表过滤基于它）
    #[arg(short = 'C', long = "cd", value_name = "DIR")]
    cd: Option<PathBuf>,

    /// 开输入延迟分段追踪（read→handle→frame + 字间隔），日志写 %TEMP%\wem-input-trace.log。
    /// 性能问题的第一步永远是先开它拿数据（等价于环境变量 WEM_TUI_TRACE_INPUT=1，
    /// 但不用记两个 shell 各自的设变量语法）
    #[arg(long = "trace-input")]
    trace_input: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// 服务模式：常驻后台（HTTP/WS），终端与桌面端的共用内核
    Daemon {
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        // 开发构建默认偏移一档（见 wem_layout::default_port）
        #[arg(long, default_value_t = wem_layout::default_port())]
        port: u16,
    },
    /// 非交互执行：发一条指令，流式输出到 stdout，退出码反映成败（脚本/CI 用）
    Run {
        /// 要执行的指令
        #[arg(short = 'p', long = "print", value_name = "PROMPT")]
        prompt: String,
    },
    /// 打印数据目录布局：配置、数据库、日志、会话、本地模型各在哪
    Paths,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    // 追踪开关只在这里合流一次：命令行开关与环境变量等价，且不再改进程环境。
    // 调试构建默认开着（要关就写 WEM_TUI_TRACE_INPUT=0）：性能问题第一步是先有数据
    let trace_input = args.trace_input
        || match std::env::var("WEM_TUI_TRACE_INPUT") {
            Ok(value) => value == "1",
            Err(_) => cfg!(debug_assertions),
        };
    match args.command {
        Some(Command::Daemon { host, port }) => {
            wem_daemon::daemon_main::run_daemon(&host, port).await?
        }
        Some(Command::Run { prompt }) => {
            let working_dir = env::resolve_working_dir(args.cd)?;
            let code = headless::run_headless(prompt, working_dir).await;
            std::process::exit(code);
        }
        Some(Command::Paths) => print_paths(),
        None => client::run_tui(args.cd, trace_input).await?,
    }
    Ok(())
}

/// wem paths：安装排障的第一站——东西到底放在哪，一条命令看清
fn print_paths() {
    use wem_layout::{config_path, data_root, default_db_path, is_dev, log_dir, sessions_root};
    let mode = if is_dev() { "开发" } else { "生产" };
    println!("Wem 数据目录（{mode}模式）");
    println!("  数据根    {}", data_root().display());
    println!("  配置      {}", config_path().display());
    println!(
        "  数据库    {}（wem.json 的 database.path 或 WEM_DB_PATH 可覆盖）",
        default_db_path().display()
    );
    println!("  日志      {}", log_dir().display());
    println!("  会话      {}", sessions_root().display());
    println!(
        "  发现文件  {}（端口与鉴权令牌，客户端据此连 daemon）",
        wem_layout::discovery::path().display()
    );
    println!(
        "  本地模型  {}",
        data_root().join("models").join("asr").display()
    );
}
