//! 不在知识库里的文档：按路径打开一个包，把整棵树写回原来的文件。
//!
//! 不查索引，也不进索引：包是自包含的，正文和资源都在这一个文件里。版本号和知识库里的
//! 文档同一套语义——这一版正文的哈希，读时交回，存时核对，对不上就不写。

use std::path::{Path, PathBuf};
use std::sync::PoisonError;

use crate::editing::{OpError, check};
use crate::index::rows;
use crate::tree::DocTree;
use crate::wemd::{Package, PackageError, validate};
use crate::workspace::{DocumentSnapshot, MissingDocument};

// ─── 错误 ────────────────────────────────────────────────────────

/// 打开或保存一篇不在知识库里的文档失败。
#[derive(Debug, thiserror::Error)]
pub enum StandaloneError {
    #[error(transparent)]
    Missing(#[from] MissingDocument),
    #[error("读写 {path} 失败: {source}")]
    Package {
        path: PathBuf,
        #[source]
        source: PackageError,
    },
    #[error("{path} 在你读过之后被别人改过了，重读之后再改")]
    Stale { path: PathBuf },
    #[error("保存 {path} 失败: {source}")]
    Invalid {
        path: PathBuf,
        #[source]
        source: OpError,
    },
    #[error("保存 {path} 失败：树是文档 {found} 的，文件里是 {expected}")]
    DifferentDoc {
        path: PathBuf,
        expected: String,
        found: String,
    },
}

// ─── 打开与保存 ──────────────────────────────────────────────────

/// 打开一篇不在知识库里的文档：读路径上的包，交回整棵树和这一版的版本号。
pub fn open(path: &Path) -> Result<DocumentSnapshot, StandaloneError> {
    let package = load(path)?;
    snapshot(&package, path)
}

/// 保存一篇不在知识库里的文档：整棵树写回原文件，先写临时文件再改名，中途失败原文件完好。
///
/// expected_version 是调用方读到的版本号，必带：文件此后被别人改过（版本对不上），这次
/// 保存被拒绝，文件不动。版本核对挡住跨进程的静默覆盖（别的编辑器、另一个 daemon）；
/// 同一进程里同一路径的并发保存与知识库收录由按路径的锁串行（见 path_locks）。树要先
/// 过一遍规则：结构要合法，每个块要符合它的类型。
pub fn save(
    path: &Path,
    tree: DocTree,
    expected_version: &str,
) -> Result<DocumentSnapshot, StandaloneError> {
    // 读版本、核对、写回要串成一段：两次并发保存各自读到同一个版本、都能过核对，
    // 后写的那一份把先写的静默盖掉。收录同一个源文件也拿这把锁：它删源时，这一次
    // 保存要么还没开始（之后按 Missing / 旧版本拒绝），要么已经写完落盘
    let lock = crate::path_locks::lock_for(path);
    let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
    let mut package = load(path)?;
    let current = version_of(&package, path)?;
    if expected_version != current {
        return Err(StandaloneError::Stale {
            path: path.to_path_buf(),
        });
    }
    if tree.id != package.doc.id {
        return Err(StandaloneError::DifferentDoc {
            path: path.to_path_buf(),
            expected: package.doc.id.clone(),
            found: tree.id,
        });
    }
    validate(&tree).map_err(|source| invalid(path, OpError::Doc(source)))?;
    check(&tree).map_err(|source| invalid(path, OpError::Invalid(source)))?;
    package.doc = tree;
    package
        .save(path)
        .map_err(|source| StandaloneError::Package {
            path: path.to_path_buf(),
            source,
        })?;
    snapshot(&package, path)
}

// ─── 内部 ────────────────────────────────────────────────────────

/// 读路径上的包。路径上不是一个文件时，就是找不到这篇文档。
fn load(path: &Path) -> Result<Package, StandaloneError> {
    if !path.is_file() {
        return Err(StandaloneError::Missing(MissingDocument {
            path: path.to_path_buf(),
        }));
    }
    Package::open(path).map_err(|source| StandaloneError::Package {
        path: path.to_path_buf(),
        source,
    })
}

/// 这一版的快照：树和版本号。
fn snapshot(package: &Package, path: &Path) -> Result<DocumentSnapshot, StandaloneError> {
    Ok(DocumentSnapshot {
        version: version_of(package, path)?,
        document: package.doc.clone(),
    })
}

/// 这一版正文的哈希，和知识库文档的版本号同一个算法。
fn version_of(package: &Package, path: &Path) -> Result<String, StandaloneError> {
    rows::content_hash(&package.doc).map_err(|source| StandaloneError::Package {
        path: path.to_path_buf(),
        source: PackageError::Body(source),
    })
}

fn invalid(path: &Path, source: OpError) -> StandaloneError {
    StandaloneError::Invalid {
        path: path.to_path_buf(),
        source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wemd::{AssetId, parse};

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

    /// 一个不在任何知识库里的文档文件：一个带标题的段落，和一张图。
    fn save_sample(dir: &Path) -> (PathBuf, Package) {
        let text = format!(
            r#"{{"id":"d1","type":"doc","title":"草稿","children":[
  {{"id":"p1","type":"paragraph","content":"原来的一段"}},
  {{"id":"a1","type":"image","ref":"{}"}}
]}}"#,
            AssetId::of(PNG).hex()
        );
        let mut package = Package::new(parse(&text).unwrap());
        package.put_asset(PNG.to_vec(), Some("image/png"));
        let path = dir.join("随便叫什么.wemd");
        package.save(&path).unwrap();
        (path, package)
    }

    #[test]
    fn a_file_can_be_opened_changed_and_saved_back() {
        let dir = tempfile::tempdir().unwrap();
        let (path, package) = save_sample(dir.path());

        let opened = open(&path).unwrap();
        assert_eq!(opened.document, package.doc, "打开拿到的就是包里的树");
        assert_eq!(opened.version.len(), 32);

        // 在树上改：换掉正文、改标题，再存回去
        let mut tree = opened.document.clone();
        tree.title = "定稿".to_string();
        tree.children[0].content = Some("改过的一段".to_string());
        let saved = save(&path, tree.clone(), &opened.version).unwrap();
        assert_eq!(saved.document, tree);
        assert_ne!(saved.version, opened.version, "内容变了，版本跟着变");

        // 重新打开：文件和存下的那一版一致，资源也跟着留下了
        let reopened = open(&path).unwrap();
        assert_eq!(reopened, saved);
        assert_eq!(
            Package::open(&path).unwrap().assets,
            package.assets,
            "存盘换了正文，包里的资源还在"
        );
    }

    #[test]
    fn a_stale_version_is_refused_and_the_file_stays_put() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _) = save_sample(dir.path());
        let first = open(&path).unwrap();

        let mut tree = first.document.clone();
        tree.children[0].content = Some("第一版改".to_string());
        let second = save(&path, tree.clone(), &first.version).unwrap();

        // 还拿着第一版的版本号来存：拒绝，文件停在第二次存下的样子
        let mut stale = tree.clone();
        stale.children[0].content = Some("过期的改动".to_string());
        let error = save(&path, stale, &first.version).unwrap_err();
        assert!(matches!(error, StandaloneError::Stale { .. }), "{error}");
        assert_eq!(open(&path).unwrap(), second);
    }

    #[test]
    fn a_file_changed_elsewhere_makes_the_next_save_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _) = save_sample(dir.path());
        let opened = open(&path).unwrap();

        // 别的工具直接改了文件
        let mut outside = Package::open(&path).unwrap();
        outside.doc.children[0].content = Some("别处改的".to_string());
        outside.save(&path).unwrap();
        let on_disk = Package::open(&path).unwrap();

        let mut mine = opened.document.clone();
        mine.children[0].content = Some("我改的".to_string());
        let error = save(&path, mine, &opened.version).unwrap_err();
        assert!(matches!(error, StandaloneError::Stale { .. }), "{error}");
        assert_eq!(
            Package::open(&path).unwrap(),
            on_disk,
            "被拒绝的保存没碰文件"
        );
    }

    #[test]
    fn an_invalid_tree_is_refused_and_the_file_is_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _) = save_sample(dir.path());
        let opened = open(&path).unwrap();
        let on_disk = std::fs::read(&path).unwrap();

        // 段落里塞子块：不合规则
        let mut tree = opened.document.clone();
        tree.children[0].children.push(crate::tree::BlockNode {
            id: "p2".to_string(),
            block_type: "paragraph".to_string(),
            content: Some("塞进来的".to_string()),
            reference: None,
            props: Default::default(),
            children: Vec::new(),
        });
        let error = save(&path, tree, &opened.version).unwrap_err();
        assert!(matches!(error, StandaloneError::Invalid { .. }), "{error}");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            on_disk,
            "写之前被拒，文件没动"
        );
    }

    #[test]
    fn saving_back_some_other_document_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _) = save_sample(dir.path());
        let opened = open(&path).unwrap();
        let mut tree = opened.document;
        tree.id = "d2".to_string();
        let error = save(&path, tree, &opened.version).unwrap_err();
        assert!(
            matches!(error, StandaloneError::DifferentDoc { .. }),
            "{error}"
        );
    }

    #[test]
    fn a_missing_or_broken_file_cannot_be_opened() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("没有这篇.wemd");
        assert!(matches!(open(&missing), Err(StandaloneError::Missing(_))));
        assert!(
            matches!(open(dir.path()), Err(StandaloneError::Missing(_))),
            "文件夹不是文档"
        );

        let broken = dir.path().join("坏文件.wemd");
        std::fs::write(&broken, b"not a zip").unwrap();
        assert!(matches!(
            open(&broken),
            Err(StandaloneError::Package { .. })
        ));
        assert!(matches!(
            save(&broken, DocTree::new("d1", "标题"), "随便一个版本"),
            Err(StandaloneError::Package { .. })
        ));
    }

    /// 同一路径两次并发保存：都拿旧版本号来，只有先拿到锁的那次能写，
    /// 后一次看到版本变了，按 Stale 拒绝
    #[test]
    fn concurrent_saves_of_one_path_keep_exactly_one_winner() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _) = save_sample(dir.path());
        let opened = open(&path).unwrap();
        let mut first = opened.document.clone();
        first.children[0].content = Some("甲改的".to_string());
        let mut second = opened.document.clone();
        second.children[0].content = Some("乙改的".to_string());
        let barrier = std::sync::Barrier::new(2);

        let (results, final_doc) = std::thread::scope(|scope| {
            let run = |tree: DocTree| {
                let path = path.clone();
                let version = opened.version.clone();
                let barrier = &barrier;
                scope.spawn(move || {
                    barrier.wait();
                    save(&path, tree, &version)
                })
            };
            let first_result = run(first.clone());
            let second_result = run(second.clone());
            let results = vec![first_result.join().unwrap(), second_result.join().unwrap()];
            (results, open(&path).unwrap().document)
        });

        let winners = results.iter().filter(|result| result.is_ok()).count();
        assert_eq!(winners, 1, "并发保存只有一次能过版本核对: {results:?}");
        assert!(
            results
                .iter()
                .any(|result| matches!(result, Err(StandaloneError::Stale { .. }))),
            "输的那次按 Stale 拒绝: {results:?}"
        );
        let winner = if results[0].is_ok() { &first } else { &second };
        assert_eq!(&final_doc, winner, "文件停在赢家那一版");
    }
}
