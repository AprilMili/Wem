//! 一篇文档的读与改：打开、按块 ID 取块、在树上改、放进和取出资源、新建、改标题。
//! 都落在这一篇的包上：存盘、换文件名、重建这一篇的索引。

use std::collections::BTreeMap;
use std::path::Path;

use wem_db::DocRows;

use crate::editing::OpError;
use crate::index::{DocEntry, rows};
use crate::tree::DocTree;
use crate::wemd::{Asset, AssetId, BodyError, Package, PackageError, new_id};

use super::WorkspaceError;
use super::naming::{file_name, folder_of, folder_path};
use super::scan::{file_facts, relative_string};
use super::types::{AssetsPutResult, BlockLookup, DocumentSnapshot};
use super::workspace::Workspace;

impl Workspace {
    /// 打开工作空间里的一篇文档：按 ID 找到它的包，读出整棵树和这一版的版本号。
    pub fn open_document(&self, doc_id: &str) -> Result<DocumentSnapshot, WorkspaceError> {
        let known = self.locate(doc_id)?;
        let package = self.load(&self.root.join(&known.path), &known.path)?;
        opened(&package, &known.path)
    }

    /// 按块 ID 取块本身，连子块一起，从它所在的包里读。找不到的块，doc_id、doc_title
    /// 和 block 都是空的。只碰索引和读文件，不改任何东西。
    pub fn lookup(&self, block_ids: &[String]) -> Result<Vec<BlockLookup>, WorkspaceError> {
        let mut packages: BTreeMap<String, Package> = BTreeMap::new();
        let mut found = Vec::with_capacity(block_ids.len());
        for block_id in block_ids {
            let missing = || BlockLookup {
                block_id: block_id.clone(),
                doc_id: None,
                doc_title: None,
                block: None,
            };
            let Some(doc_id) = self.index.doc_of_block(block_id)? else {
                found.push(missing());
                continue;
            };
            let Some(known) = self.index.doc_by_id(&doc_id)? else {
                found.push(missing());
                continue;
            };
            if !packages.contains_key(&known.path) {
                packages.insert(
                    known.path.clone(),
                    self.load(&self.root.join(&known.path), &known.path)?,
                );
            }
            found.push(BlockLookup {
                block_id: block_id.clone(),
                doc_id: Some(doc_id),
                doc_title: Some(known.title),
                block: packages[&known.path].doc.get(block_id).cloned(),
            });
        }
        Ok(found)
    }

    /// 改动不合规，或者存盘失败，磁盘上的文件不变。存盘成功但索引没写进去时，文件
    /// 已经是新的，下一次扫描会把索引补齐。
    ///
    /// expected_hash 是调用方读到的哪一版的正文哈希。给了它，而文档此后被别人改过，
    /// 这次修改就拒绝，调用方重读之后再来。不给就是不检查，按锚点生效。
    pub fn edit(
        &self,
        doc_id: &str,
        expected_hash: Option<&str>,
        change: impl FnOnce(&mut DocTree) -> Result<(), OpError>,
    ) -> Result<DocumentSnapshot, WorkspaceError> {
        let (known, mut package) = self.open_checked(doc_id, expected_hash)?;
        let absolute = self.root.join(&known.path);
        change(&mut package.doc).map_err(|source| WorkspaceError::Op {
            path: known.path.clone(),
            source,
        })?;
        save_package(&package, &known.path, &absolute)?;
        self.reindex(&package, &known.path, &absolute)
    }

    /// 往一篇文档的包里放进一份资源，交回这一版的快照和资源的 ID。
    ///
    /// 资源不进索引行，正文也没动，所以存盘之后不重建索引，只把索引里记的文件时间和
    /// 大小对上，下一次扫描才不会把它当成变了的文件重新打开。
    pub fn put_asset(
        &self,
        doc_id: &str,
        expected_hash: Option<&str>,
        bytes: Vec<u8>,
        mime: Option<&str>,
    ) -> Result<AssetsPutResult, WorkspaceError> {
        let (known, mut package) = self.open_checked(doc_id, expected_hash)?;
        let absolute = self.root.join(&known.path);
        let asset_id = package.put_asset(bytes, mime);
        save_package(&package, &known.path, &absolute)?;
        self.index
            .relocate(doc_id, &known.path, file_facts(&absolute)?)?;
        Ok(AssetsPutResult {
            snapshot: opened(&package, &known.path)?,
            asset_id: asset_id.hex(),
        })
    }

    /// 按 ID 读出一篇文档里的一份资源。
    pub fn asset(&self, doc_id: &str, asset_id: &str) -> Result<Asset, WorkspaceError> {
        let known = self.locate(doc_id)?;
        let not_found = || WorkspaceError::UnknownAsset {
            doc_id: doc_id.to_string(),
            asset_id: asset_id.to_string(),
        };
        let Some(id) = AssetId::from_hex(asset_id) else {
            return Err(not_found());
        };
        let mut package = self.load(&self.root.join(&known.path), &known.path)?;
        package.assets.remove(&id).ok_or_else(not_found)
    }

    /// 新建一篇空文档，ID 由这里生成。folder 是相对工作空间根的文件夹，空串就是根。
    pub fn create(&self, folder: &str, title: &str) -> Result<DocumentSnapshot, WorkspaceError> {
        let folder = folder_path(folder)?;
        let package = Package::new(DocTree::new(new_id(), title));
        self.write(&package, &folder, None)
    }

    /// 改标题。文件名跟着标题走，所以文件可能被改名。
    pub fn rename(
        &self,
        doc_id: &str,
        expected_hash: Option<&str>,
        title: &str,
    ) -> Result<DocumentSnapshot, WorkspaceError> {
        let (known, mut package) = self.open_checked(doc_id, expected_hash)?;
        if package.doc.title == title {
            return opened(&package, &known.path);
        }
        package.doc.title = title.to_string();
        let folder = folder_of(&known.path);
        self.write(&package, &folder, Some(&known.path))
    }

    /// 把一个包写进一个文件夹，文件名按标题定，再记进索引。previous 是它原来所在的
    /// 路径：写了新文件之后把旧文件删掉。文件名没变的时候就是原地覆盖。
    fn write(
        &self,
        package: &Package,
        folder: &Path,
        previous: Option<&str>,
    ) -> Result<DocumentSnapshot, WorkspaceError> {
        let directory = self.root.join(folder);
        std::fs::create_dir_all(&directory).map_err(|source| WorkspaceError::Walk {
            path: directory,
            source,
        })?;
        let name = file_name(&self.root, folder, &package.doc.title, &package.doc.id);
        let path = relative_string(&folder.join(name));
        let absolute = self.root.join(&path);
        save_package(package, &path, &absolute)?;
        let snapshot = self.reindex(package, &path, &absolute)?;
        if let Some(previous) = previous
            && previous != path
        {
            self.drop_previous(previous, &absolute);
        }
        Ok(snapshot)
    }

    /// 改名或换文件夹之后，旧路径上的文件不要了。
    ///
    /// 只差大小写的两个路径在 Windows 和 macOS 默认的文件系统上是同一个文件，存盘已经把它
    /// 覆盖了：这时删旧路径就是把刚存的删掉，所以改成把磁盘上的名字换成新的写法。
    /// 两个路径都 canonicalize 之后比较，拿不到就按不同的文件处理。
    fn drop_previous(&self, previous: &str, current: &Path) {
        let old = self.root.join(previous);
        let same_file = std::fs::canonicalize(&old)
            .ok()
            .zip(std::fs::canonicalize(current).ok())
            .is_some_and(|(a, b)| a == b);
        let dropped = if same_file {
            std::fs::rename(&old, current)
        } else {
            std::fs::remove_file(&old)
        };
        if let Err(source) = dropped {
            // 旧文件删不掉不算失败：新文件已经写好，索引也指向它。留下的旧文件下一次扫描
            // 会作为副本报出来，不会被采用
            tracing::warn!(path = previous, %source, "改名之后旧文件没有删掉");
        }
    }

    /// 存盘之后重建这一篇的索引，交回这一版的快照。文件的时间按存盘之后的算。
    pub(super) fn reindex(
        &self,
        package: &Package,
        path: &str,
        absolute: &Path,
    ) -> Result<DocumentSnapshot, WorkspaceError> {
        let rows = rows_of(package, path)?;
        self.index.replace(&rows, path, file_facts(absolute)?)?;
        Ok(DocumentSnapshot {
            version: rows.content_hash,
            document: package.doc.clone(),
        })
    }

    /// 一篇文档在索引里登记的位置。
    fn locate(&self, doc_id: &str) -> Result<DocEntry, WorkspaceError> {
        self.index
            .doc_by_id(doc_id)?
            .ok_or_else(|| WorkspaceError::UnknownDoc(doc_id.to_string()))
    }

    /// 打开一篇文档，并按调用方给的版本核对。版本对不上就不打开。
    pub(super) fn open_checked(
        &self,
        doc_id: &str,
        expected_hash: Option<&str>,
    ) -> Result<(DocEntry, Package), WorkspaceError> {
        let known = self.locate(doc_id)?;
        let package = self.load(&self.root.join(&known.path), &known.path)?;
        if let Some(expected) = expected_hash
            && version_of(&package, &known.path)? != expected
        {
            return Err(WorkspaceError::Stale {
                doc_id: doc_id.to_string(),
            });
        }
        Ok((known, package))
    }
}

// ─── 从一篇文档读出结果 ──────────────────────────────────────────────

/// 交给调用方的：树，和这一版的版本号。
fn opened(package: &Package, path: &str) -> Result<DocumentSnapshot, WorkspaceError> {
    Ok(DocumentSnapshot {
        version: version_of(package, path)?,
        document: package.doc.clone(),
    })
}

/// 这一版正文的哈希。只用哈希的时候不把整篇的索引行都算出来。
fn version_of(package: &Package, path: &str) -> Result<String, WorkspaceError> {
    rows::content_hash(&package.doc).map_err(|source| body_error(path, source))
}

/// 把一个包算成索引行。树不合法时这里就会报错。
pub(super) fn rows_of(package: &Package, path: &str) -> Result<DocRows, WorkspaceError> {
    rows::of(package).map_err(|source| body_error(path, source))
}

/// 存成一个文件；存盘的错误带上文档在工作空间里的相对路径。
fn save_package(package: &Package, path: &str, absolute: &Path) -> Result<(), WorkspaceError> {
    package
        .save(absolute)
        .map_err(|source| WorkspaceError::Package {
            path: path.to_string(),
            source,
        })
}

/// 正文不合法挂在这篇文档的路径上，和读包失败一样报出去。
fn body_error(path: &str, source: BodyError) -> WorkspaceError {
    WorkspaceError::Package {
        path: path.to_string(),
        source: PackageError::Body(source),
    }
}
