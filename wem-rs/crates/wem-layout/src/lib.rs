//! wem-layout — wem 在这台机器上的目录怎么摆
//!
//! 数据根、日志、会话目录、配置路径、家目录与助手的默认工作区，以及文件夹的
//! 规范形态，还有连接用的默认端口与 daemon 发现文件。这些是「这台机器上的约定」，
//! 不是两端之间的接口约定：agent、daemon、tui 三家都要用同一条，谁也不拥有它，
//! 所以单独一层，只依赖标准库与 serde（表达文件形状）。
//!
//! 跨进程传递的形状（FolderInfo、FolderSummary）不在这里，在 wem-protocol；
//! 采集动作（跑 git、向上找仓库根）在 wem-agent 的 folder.rs。

#![warn(unreachable_pub)]

mod normalize_folder;
mod paths;
mod port;

pub mod discovery;

pub use normalize_folder::normalize_folder;
pub use paths::{
    CONFIG_FILE_NAME, assistant_working_dir, config_path, contained_path, data_root,
    default_db_path, ensure_layout, is_dev, log_dir, resolve_path, session_dir, sessions_root,
    strip_verbatim, wem_home,
};
pub use port::{DEFAULT_PORT, DEV_PORT_OFFSET, WS_PATH, default_port, ws_url};
