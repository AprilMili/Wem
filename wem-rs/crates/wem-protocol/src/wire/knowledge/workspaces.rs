//! workspaces.open / workspaces.list 的形状：打开着的工作空间与它的句柄。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// 一个打开着的工作空间：一个文件夹，加它的 .wem 目录。
///
/// id 是 daemon 给这个工作空间发的句柄，下面的方法都带着它。不带文件夹的完整路径，
/// 因为路径在 Windows 上有大小写、分隔符、长路径前缀几种写法，同一个文件夹能写出
/// 几个不同的串。root 是规范之后的路径，给界面显示用。句柄只在这一个 daemon 进程里有效。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WorkspaceInfoView {
    pub id: String,
    pub root: String,
    /// 文件夹的名字，界面上的工作空间列表用它。
    pub name: String,
}

/// workspaces.open 的参数：一个已经存在的文件夹。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WorkspacesOpenParams {
    pub path: String,
}

/// workspaces.open 的返回。这个文件夹已经打开过时，交回的是原来那个句柄。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WorkspacesOpenResult {
    pub workspace: WorkspaceInfoView,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct WorkspacesListResult {
    pub workspaces: Vec<WorkspaceInfoView>,
}
