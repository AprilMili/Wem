//! 工作区的形状 — folder.info 的返回
//!
//! 只有两端传的形状：客户端拿它展示，内核按它填值。采集动作（跑 git、向上找
//! 仓库根）在 wem-agent 的 folder.rs；目录约定（数据根、家目录、文件夹的规范
//! 形态）在 wem-layout。客户端要这些信息时经 folder.info 取，不自己跑 git。

use serde::{Deserialize, Serialize};

/// 文件夹信息（folder.info 的返回）：客户端展示用——文件夹名、当前分支、
/// 未提交变更数。数据由内核采集（同一份也进模型的环境快照），客户端不再
/// 自己跑 git。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FolderInfo {
    /// 文件夹名（仓库根 basename；非 git 目录退回目录名）
    pub name: String,
    /// 当前分支；非 git 目录为 None
    pub git_branch: Option<String>,
    /// 未提交变更数
    #[serde(rename = "git_dirty")]
    pub git_dirty_files: u32,
}
