//! 发现知识库：在一个文件夹的树里找带 `.wem` 的子文件夹。
//!
//! 找到几个算几个，不只认最浅的那一个。只跳过点开头的文件夹（`.git`、`.wem`、`.venv`
//! 这类）和 `node_modules`、`target` 这类装依赖、构建产物的文件夹：里面不会有知识库，
//! 翻一遍却很慢。其余全翻——任何忽略规则都不看（`.gitignore`、`.ignore`、
//! `.git/info/exclude`、全局 gitignore）：笔记文件夹常被顺手写进忽略，那是用户别的工具
//! 的事，不是知识库的事。

use std::path::{Path, PathBuf};

use super::WorkspaceError;
use super::workspace::{META_DIR, canonical_root};

/// 装依赖、构建产物的文件夹不往下翻。
const SKIPPED_DIRS: &[&str] = &["node_modules", "target"];

/// 一趟发现最多翻这么多个条目（文件与文件夹各算一个）。翻每个条目都是一次目录读/stat，
/// 十万个文件的树已经不是笔记目录了。防的是把整棵大仓库翻完：界面那边等着这一次 RPC，
/// 翻过头只会拖到超时、一个都拿不到；到上限就交回已经找到的知识库。
const MAX_VISITED_ENTRIES: usize = 50_000;

/// 一个发现的知识库：文件夹的路径和名字。它已经有 `.wem`，还没有打开。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredWorkspace {
    pub path: PathBuf,
    pub name: String,
}

/// 一个文件夹的树里全部带 `.wem` 的文件夹，按路径排。传进去的那个文件夹自己带 `.wem`
/// 也算一个。文件夹不存在或者不是文件夹时打不开它。
pub fn discover(root: &Path) -> Result<Vec<DiscoveredWorkspace>, WorkspaceError> {
    discover_up_to(root, MAX_VISITED_ENTRIES)
}

/// 同 discover，但翻到 max_visited 个条目就收手。上限是参数是为了测得到那条路：真实
/// 上限下不可能造出五万个文件。
fn discover_up_to(
    root: &Path,
    max_visited: usize,
) -> Result<Vec<DiscoveredWorkspace>, WorkspaceError> {
    let root = canonical_root(root)?;
    let walk = ignore::WalkBuilder::new(&root)
        .hidden(true)
        .git_ignore(false)
        .ignore(false)
        .git_exclude(false)
        .git_global(false)
        .filter_entry(|entry| !is_skipped_dir(entry))
        .build();
    let mut found = Vec::new();
    for (visited, entry) in walk.flatten().enumerate() {
        if visited >= max_visited {
            tracing::warn!(
                root = %root.display(),
                max_visited,
                "文件夹里的条目太多，这一趟先交回已经找到的知识库"
            );
            break;
        }
        if !entry.file_type().is_some_and(|kind| kind.is_dir()) {
            continue;
        }
        let dir = entry.path();
        if !dir.join(META_DIR).is_dir() {
            continue;
        }
        let name = dir
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        found.push(DiscoveredWorkspace {
            path: dir.to_path_buf(),
            name,
        });
    }
    found.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(found)
}

fn is_skipped_dir(entry: &ignore::DirEntry) -> bool {
    entry.file_type().is_some_and(|kind| kind.is_dir())
        && entry
            .file_name()
            .to_str()
            .is_some_and(|name| SKIPPED_DIRS.contains(&name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn init_workspace(path: &Path) {
        std::fs::create_dir_all(path.join(META_DIR)).unwrap();
    }

    #[test]
    fn finds_every_workspace_in_the_tree_nested_ones_included() {
        let dir = tempfile::tempdir().unwrap();
        init_workspace(dir.path());
        init_workspace(&dir.path().join("甲"));
        init_workspace(&dir.path().join("甲").join("乙"));
        std::fs::create_dir_all(dir.path().join("不是知识库")).unwrap();

        let found: Vec<PathBuf> = discover(dir.path())
            .unwrap()
            .into_iter()
            .map(|workspace| workspace.path)
            .collect();
        let mut expected: Vec<PathBuf> = [
            dir.path().to_path_buf(),
            dir.path().join("甲"),
            dir.path().join("甲").join("乙"),
        ]
        .into_iter()
        .map(|path| dunce::canonicalize(path).unwrap())
        .collect();
        expected.sort();
        assert_eq!(
            found, expected,
            "根自己、子文件夹、孙文件夹，找到几个算几个，按路径排"
        );
    }

    #[test]
    fn hidden_and_build_folders_are_not_searched() {
        let dir = tempfile::tempdir().unwrap();
        init_workspace(&dir.path().join("资料"));
        init_workspace(&dir.path().join(".隐藏"));
        init_workspace(&dir.path().join(".git"));
        init_workspace(&dir.path().join("node_modules"));
        init_workspace(&dir.path().join("node_modules").join("包"));
        init_workspace(&dir.path().join("target"));
        init_workspace(&dir.path().join("资料").join("node_modules"));

        let paths: Vec<PathBuf> = discover(dir.path())
            .unwrap()
            .into_iter()
            .map(|found| found.path)
            .collect();
        assert_eq!(
            paths,
            vec![dunce::canonicalize(dir.path().join("资料")).unwrap()]
        );
    }

    #[test]
    fn a_folder_without_any_workspace_finds_nothing() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        assert!(discover(dir.path()).unwrap().is_empty());
    }

    /// 被 .gitignore 忽略的文件夹也可能是知识库（笔记常被顺手加进忽略）：也要找到
    #[test]
    fn a_gitignored_workspace_is_still_found() {
        let dir = tempfile::tempdir().unwrap();
        // 有 .git 才会真的按 .gitignore 过滤：测试得先把那些规则立起来
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        init_workspace(dir.path());
        init_workspace(&dir.path().join("笔记"));
        std::fs::write(dir.path().join(".gitignore"), "笔记/\n").unwrap();

        let found = discover(dir.path()).unwrap();
        let names: Vec<&str> = found.iter().map(|w| w.name.as_str()).collect();
        assert!(
            names.contains(&"笔记"),
            "被 .gitignore 忽略的 WemNotes 也得发现: {names:?}"
        );
    }

    /// 别的忽略源（.ignore、.git/info/exclude）同样不看：只跳点开头目录与 SKIPPED_DIRS
    #[test]
    fn other_ignore_files_do_not_hide_a_workspace() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".git").join("info")).unwrap();
        init_workspace(dir.path());
        init_workspace(&dir.path().join("笔记"));
        init_workspace(&dir.path().join("另一篇"));
        std::fs::write(dir.path().join(".ignore"), "笔记/\n").unwrap();
        std::fs::write(
            dir.path().join(".git").join("info").join("exclude"),
            "另一篇/\n",
        )
        .unwrap();

        let found = discover(dir.path()).unwrap();
        let names: Vec<&str> = found.iter().map(|w| w.name.as_str()).collect();
        assert!(
            names.contains(&"笔记"),
            ".ignore 里写的知识库也得发现: {names:?}"
        );
        assert!(
            names.contains(&"另一篇"),
            ".git/info/exclude 里写的知识库也得发现: {names:?}"
        );
    }

    /// 翻到上限就交回已经找到的（不报错）：上限防的是把大仓库翻到超时、一个都拿不到
    #[test]
    fn hitting_the_visit_limit_returns_what_was_found_so_far() {
        let dir = tempfile::tempdir().unwrap();
        init_workspace(dir.path());
        for index in 0..50 {
            std::fs::write(dir.path().join(format!("f{index:02}.txt")), "x").unwrap();
        }

        // 根自己是遍历器的第一个条目：只看一个条目就收手，找到的只有根
        let found = discover_up_to(dir.path(), 1).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].path,
            dunce::canonicalize(dir.path()).unwrap(),
            "到上限不报错，交回已经找到的"
        );
    }

    #[test]
    fn a_missing_or_non_folder_root_cannot_be_searched() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(
            discover(&dir.path().join("没有这个")),
            Err(WorkspaceError::OpenRoot { .. })
        ));
        let file = dir.path().join("笔记.wemd");
        std::fs::write(&file, b"x").unwrap();
        assert!(matches!(
            discover(&file),
            Err(WorkspaceError::NotAFolder { .. })
        ));
    }

    #[test]
    fn found_workspaces_carry_their_folder_name() {
        let dir = tempfile::tempdir().unwrap();
        init_workspace(&dir.path().join("笔记"));
        let found = discover(dir.path()).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name, "笔记");
    }
}
