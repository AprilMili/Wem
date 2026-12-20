//! 固定事实的探针：构造时给一份环境快照，问什么答什么。
//! 给测试与独立使用：不跑 git、不找仓库根，组装出的 system 可逐字节复现

use std::path::{Path, PathBuf};

use super::EnvironmentProbe;

pub struct FixedProbe {
    /// repo_root 的回答（None = 把问的目录原样返回）
    pub repo_root: Option<PathBuf>,
    pub folder_name: Option<String>,
    pub git_branch: Option<String>,
    pub git_dirty_files: u32,
    /// 说明书文件名；空 = 没有文件夹说明书
    pub doc_names: Vec<String>,
    /// 用户级说明书路径；None = 没有
    pub user_instructions: Option<PathBuf>,
}

impl FixedProbe {
    /// 什么事实都没有：非 git 目录、没有说明书
    pub fn none() -> Self {
        Self {
            repo_root: None,
            folder_name: None,
            git_branch: None,
            git_dirty_files: 0,
            doc_names: Vec::new(),
            user_instructions: None,
        }
    }
}

impl Default for FixedProbe {
    fn default() -> Self {
        Self::none()
    }
}

impl EnvironmentProbe for FixedProbe {
    fn repo_root(&self, dir: &Path) -> PathBuf {
        self.repo_root.clone().unwrap_or_else(|| dir.to_path_buf())
    }

    fn folder_name(&self, dir: &Path) -> String {
        self.folder_name
            .clone()
            .unwrap_or_else(|| super::git::folder_name(dir))
    }

    fn git_status(&self, _dir: &Path) -> (Option<String>, u32) {
        (self.git_branch.clone(), self.git_dirty_files)
    }

    fn user_instructions(&self) -> Option<PathBuf> {
        self.user_instructions.clone()
    }

    fn doc_names(&self) -> Vec<String> {
        self.doc_names.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 问什么答什么：分支、根、说明书名都按构造时给的来，不看目录
    #[test]
    fn answers_come_from_the_snapshot_not_the_directory() {
        let probe = FixedProbe {
            repo_root: Some(PathBuf::from("/r")),
            folder_name: Some("r".into()),
            git_branch: Some("main".into()),
            git_dirty_files: 2,
            doc_names: vec!["AGENTS.md".into()],
            user_instructions: None,
        };
        let dir = Path::new("/r/src");
        assert_eq!(probe.repo_root(dir), PathBuf::from("/r"));
        assert_eq!(probe.folder_name(dir), "r");
        assert_eq!(probe.git_status(dir), (Some("main".into()), 2));
        assert_eq!(probe.doc_names(), vec!["AGENTS.md".to_string()]);
        assert!(probe.user_instructions().is_none());
    }
}
