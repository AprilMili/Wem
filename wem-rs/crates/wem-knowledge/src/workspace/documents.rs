//! 一篇文档的读与改：打开、按块 ID 取块、在树上改、放进和取出资源、新建、改标题。
//! 都落在这一篇的包上：存盘、换文件名、重建这一篇的索引。

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::sync::PoisonError;

use tempfile::NamedTempFile;

use wem_db::DocRows;

use crate::editing::{OpError, check};
use crate::index::{BlockConflict, BlockRef, DocEntry, rows};
use crate::tree::DocTree;
use crate::wemd::{Asset, AssetId, BodyError, Package, PackageError, new_id, validate};

use super::WorkspaceError;
use super::naming::{base_file_name, file_name, folder_of, folder_path};
use super::scan::{file_facts, relative_string};
use super::types::{AssetsPutResult, BlockLookup, DocumentSnapshot, MissingDocument};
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

    /// 改动不合规、块 ID 和别的文档撞了，或者存盘失败，磁盘上的文件不变：块 ID 的
    /// 撞车在存盘之前查（与收录同一道检查），报错时文件没动。存盘成功但索引没写进去
    /// 是另一回事，文件已经是新的，下一次扫描会把索引补齐。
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
        // 块 ID 撞了别的文档：反查会落到那一篇，索引写不进这一篇。在存盘前拒，
        // 文件与索引都保持原样
        self.ensure_unclaimed_blocks(&package.doc, Some(&known.path))?;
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

    /// 收录一篇不在知识库里的文档：把它的文件移进这个工作空间的一个文件夹，交回收录之后
    /// 的快照和它落下的相对路径。
    ///
    /// 文件名按标题定，和新建、改名同一套规则；目标文件夹不在就建出来（中途失败把
    /// 自己建的空目录拆掉）。先拷进目标目录里一个唯一临时文件，所有预检（包、文档 ID、
    /// 树、块 ID、规则）对着那份落位内容做，再不可覆盖地落位、删源：校验看到的就是
    /// 落位的那份。不用硬链接：链接跟着源 inode 变，外部写者能在校验与删源之间把内容
    /// 换掉。失败都留在原地，源文件一个字节都不动。索引不在这里更新，调用方扫一遍
    ///（`scan`）把它收进来。
    ///
    /// 源路径上持按路径的进程内锁（与 standalone::save 共用）：拷、落位、删源这段
    /// 期间，别处不能把同一文件保存成新版又恰好被这次收录删掉。
    pub fn collect(
        &self,
        folder: &str,
        source: &Path,
    ) -> Result<(DocumentSnapshot, String), WorkspaceError> {
        let folder = folder_path(folder)?;
        let source_lock = crate::path_locks::lock_for(source);
        let _source_guard = source_lock.lock().unwrap_or_else(PoisonError::into_inner);
        if !source.is_file() {
            return Err(WorkspaceError::Missing(MissingDocument {
                path: source.to_path_buf(),
            }));
        }
        let source_path = source.display().to_string();
        let directory = self.root.join(&folder);
        let created = create_folder(&directory).map_err(|source| WorkspaceError::Walk {
            path: directory.clone(),
            source,
        })?;
        let outcome = self.collect_copied(&folder, source, &source_path, &directory);
        if outcome.is_err() {
            cleanup_created(&created);
        }
        outcome
    }

    /// 收录拿到源锁之后的那一段：把源拷到目标目录里的唯一临时文件，全部预检对着
    /// 临时文件做，然后落位、删源。
    fn collect_copied(
        &self,
        folder: &Path,
        source: &Path,
        source_path: &str,
        directory: &Path,
    ) -> Result<(DocumentSnapshot, String), WorkspaceError> {
        let temp = copy_to_temp(directory, source).map_err(|error| WorkspaceError::Package {
            path: source_path.to_string(),
            source: PackageError::Io(error),
        })?;
        let package = Package::open(temp.path()).map_err(|error| WorkspaceError::Package {
            path: source_path.to_string(),
            source: error,
        })?;
        // 这篇文档已经在工作空间里（同一个文档 ID）：收不进来第二份，也不拿源文件去盖它
        if let Some(known) = self.index.doc_by_id(&package.doc.id)? {
            return Err(WorkspaceError::AlreadyCollected {
                doc_id: package.doc.id.clone(),
                path: known.path,
            });
        }
        // 正文合法性也在落位之前过一遍：挪完再到打开/写盘才发现，就要回滚
        validate(&package.doc).map_err(|source| body_error(source_path, source))?;
        // 块 ID 在工作空间里唯一（反查一篇靠它）：和索引里别的文档撞了，扫描会把它记成
        // 冲突、不进索引。预检只看块 ID
        self.ensure_unclaimed_blocks(&package.doc, None)?;
        // 规则不答应的树，扫描也会跳过它；同样是搬之前就该知道的失败
        check(&package.doc).map_err(|error| WorkspaceError::Op {
            path: source_path.to_string(),
            source: OpError::Invalid(error),
        })?;
        let name = file_name(&self.root, folder, &package.doc.title, &package.doc.id);
        let path = relative_string(&folder.join(name));
        let target = self.root.join(&path);
        land(temp, source, &target).map_err(|error| WorkspaceError::Move {
            from: source.to_path_buf(),
            to: target.clone(),
            source: error,
        })?;
        Ok((opened(&package, &path)?, path))
    }

    /// 新树里每个块 ID 必须还归这一篇：索引里已经被别的文档占着就拒（文件不动）。
    /// 收录与保存共用这一道检查，所以「存盘成功但块 ID 撞了」不再发生。
    /// doc_path 是这篇文档在工作空间里的路径（收录还没落位时这一篇只有 ID）
    fn ensure_unclaimed_blocks(
        &self,
        doc: &DocTree,
        doc_path: Option<&str>,
    ) -> Result<(), WorkspaceError> {
        for block_id in rows::block_ids(doc) {
            if let Some(owner) = self.index.doc_of_block(block_id)?
                && owner != doc.id
            {
                let owner_path = self.index.doc_by_id(&owner)?.map(|known| known.path);
                return Err(WorkspaceError::BlockConflict(BlockConflict {
                    block_id: block_id.to_string(),
                    doc: BlockRef {
                        doc_id: doc.id.clone(),
                        path: doc_path.map(str::to_string),
                    },
                    owner: BlockRef {
                        doc_id: owner,
                        path: owner_path,
                    },
                }));
            }
        }
        Ok(())
    }

    /// 改标题，或者换文件夹。
    ///
    /// folder 不给就留在原文件夹；给了就挪到那个已经存在的文件夹（空串是根），
    /// 不自动建文件夹。换文件夹时文件名按标题定、只换目录；目标位置已经有别的文件
    /// 就拒绝，不自动加序号：加不加、改成什么名由用户决定。
    pub fn rename(
        &self,
        doc_id: &str,
        expected_hash: Option<&str>,
        title: &str,
        folder: Option<&str>,
    ) -> Result<DocumentSnapshot, WorkspaceError> {
        let (known, mut package) = self.open_checked(doc_id, expected_hash)?;
        let current = folder_of(&known.path);
        let target_folder = match folder {
            Some(folder) => folder_path(folder)?,
            None => current.clone(),
        };
        if target_folder == current {
            if package.doc.title == title {
                return opened(&package, &known.path);
            }
            package.doc.title = title.to_string();
            return self.write(&package, &current, Some(&known.path));
        }
        let directory = self.root.join(&target_folder);
        if !directory.is_dir() {
            return Err(WorkspaceError::UnknownFolder(relative_string(
                &target_folder,
            )));
        }
        let path = relative_string(&target_folder.join(base_file_name(title)));
        let target = self.root.join(&path);
        if target.exists() {
            return Err(name_taken(&target_folder));
        }
        let source = self.root.join(&known.path);
        if package.doc.title == title {
            move_file(&source, &target).map_err(|error| WorkspaceError::Move {
                from: source,
                to: target.clone(),
                source: error,
            })?;
            self.index.relocate(doc_id, &path, file_facts(&target)?)?;
            return opened(&package, &path);
        }
        package.doc.title = title.to_string();
        let temp =
            package_to_temp(&package, &directory).map_err(|source| WorkspaceError::Package {
                path: path.clone(),
                source,
            })?;
        temp.persist_noclobber(&target).map_err(|error| {
            if error.error.kind() == std::io::ErrorKind::AlreadyExists {
                name_taken(&target_folder)
            } else {
                WorkspaceError::Package {
                    path: path.clone(),
                    source: PackageError::Io(error.error),
                }
            }
        })?;
        let snapshot = self.reindex(&package, &path, &target)?;
        self.drop_previous(&known.path, &target);
        Ok(snapshot)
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

/// 把源文件拷进目标目录里一个唯一名的临时文件（点开头，扫描不看它），拷全并刷盘。
/// 预检对着这个临时文件做，落位时把同一份内容不可覆盖地改名过去；源文件在落位
/// 成功之前不动。
fn copy_to_temp(directory: &Path, source: &Path) -> std::io::Result<NamedTempFile> {
    let mut temp = tempfile::Builder::new()
        .prefix(".move-")
        .tempfile_in(directory)?;
    let mut input = std::fs::File::open(source)?;
    std::io::copy(&mut input, temp.as_file_mut())?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

/// 把改过的包写进目标目录里的唯一临时文件并刷盘，等着不可覆盖地落位。
fn package_to_temp(package: &Package, directory: &Path) -> Result<NamedTempFile, PackageError> {
    let bytes = package.to_bytes()?;
    let mut temp = tempfile::Builder::new()
        .prefix(".rename-")
        .tempfile_in(directory)
        .map_err(PackageError::Io)?;
    temp.write_all(&bytes).map_err(PackageError::Io)?;
    temp.as_file().sync_all().map_err(PackageError::Io)?;
    Ok(temp)
}

/// 撞名时报出的位置：子文件夹带路径，根上叫根目录。
fn name_taken(folder: &Path) -> WorkspaceError {
    let text = relative_string(folder);
    WorkspaceError::NameTaken {
        place: if text.is_empty() {
            "根目录".to_string()
        } else {
            format!("文件夹 {text} ")
        },
    }
}

/// 建目标文件夹，交回这一趟新建出来的那些目录（叶子在前）：中途失败时按它把
/// 自己建的空目录拆掉，不留一个空壳。
fn create_folder(path: &Path) -> std::io::Result<Vec<std::path::PathBuf>> {
    let mut created = Vec::new();
    let mut current = Some(path);
    while let Some(directory) = current {
        if directory.exists() {
            break;
        }
        created.push(directory.to_path_buf());
        current = directory.parent();
    }
    std::fs::create_dir_all(path)?;
    Ok(created)
}

fn cleanup_created(created: &[std::path::PathBuf]) {
    for directory in created {
        // 失败时只拆空目录：别人若已经往里放了东西，留着它
        let _ = std::fs::remove_dir(directory);
    }
}

/// 落位已经拷好、校验过的临时文件，然后删源。目标已存在就拒、不覆盖。
/// 删源失败回滚拆掉目标，错误文案写明两处状态。
///
/// 源文件删不掉就不算移成：删源失败 → 拆掉刚落位的目标回滚 → 回一条 Move 错（源还在原处、
/// 库里没留副本）；连目标也拆不掉时两处各一份（同一内容），错误文案写明两处路径。
fn land(temp: NamedTempFile, source: &Path, target: &Path) -> std::io::Result<()> {
    land_with(temp, source, target, |path| std::fs::remove_file(path))
}

/// 把一个文件挪到新路径。同盘直接改名；跨盘时拷进目标目录里的临时文件，再按
/// collect 落地那一套不可覆盖地落位并删源，删源失败回滚目标。
fn move_file(source: &Path, target: &Path) -> std::io::Result<()> {
    move_file_with(
        source,
        target,
        |from, to| std::fs::rename(from, to),
        |path| std::fs::remove_file(path),
    )
}

/// 同 move_file，改名和删源由调用方给：测试用它们注入跨盘与删源失败
fn move_file_with(
    source: &Path,
    target: &Path,
    rename: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
    remove_source: impl FnOnce(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    match rename(source, target) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::CrossesDevices => {
            let directory = target.parent().unwrap_or_else(|| Path::new("."));
            let temp = copy_to_temp(directory, source)?;
            land_with(temp, source, target, remove_source)
        }
        Err(error) => Err(error),
    }
}

/// 同 land，删源走调用方给的函数：生产是 std::fs::remove_file，测试换掉它验回滚
fn land_with(
    temp: NamedTempFile,
    source: &Path,
    target: &Path,
    remove_source: impl FnOnce(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    // 落位时目标已经在了也一样拒；临时文件随 PersistError 一起删掉
    temp.persist_noclobber(target).map_err(|error| {
        if error.error.kind() == std::io::ErrorKind::AlreadyExists {
            std::io::Error::new(
                std::io::ErrorKind::AlreadyExists,
                format!("{} 已经存在，不覆盖", target.display()),
            )
        } else {
            error.error
        }
    })?;
    match remove_source(source) {
        Ok(()) => Ok(()),
        Err(error) => Err(rollback_move(source, target, error)),
    }
}

/// 删源失败的回滚：拆掉刚落位的目标。拆掉了报「源还在原处、库里没留副本」；拆不掉报
/// 「两处各一份」，绝不回成功
fn rollback_move(source: &Path, target: &Path, error: std::io::Error) -> std::io::Error {
    match std::fs::remove_file(target) {
        Ok(()) => std::io::Error::other(format!(
            "源文件被占用，没移成；源还在 {}，知识库里没留副本，关掉占用它的程序再试: {error}",
            source.display()
        )),
        Err(rollback) => std::io::Error::other(format!(
            "源和知识库里各有一份同名文件（同一内容），请联系处理：源 {} 没删掉（{error}），刚放进去的 {} 也没删掉（{rollback}）",
            source.display(),
            target.display()
        )),
    }
}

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

// Tests

#[cfg(test)]
mod tests {
    use super::*;

    /// 删源失败（比如源文件被别的程序占着）：回滚拆掉刚落位的目标，错误文案点名源还在
    /// 哪、库里没留副本，绝不回成功
    #[test]
    fn a_source_that_cannot_be_removed_rolls_the_target_back() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let source = dir.path().join("源.wemd");
        let target = dir.path().join("目标.wemd");
        std::fs::write(&source, b"content").expect("写源文件");

        let temp = copy_to_temp(dir.path(), &source).expect("拷到临时文件");
        let error = land_with(temp, &source, &target, |_| {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "被占用",
            ))
        })
        .expect_err("删源失败不算移成");
        let text = error.to_string();
        assert!(text.contains("源文件被占用，没移成"), "{text}");
        assert!(
            text.contains(&source.display().to_string()),
            "点名源还在哪: {text}"
        );
        assert!(text.contains("知识库里没留副本"), "{text}");
        assert!(source.is_file(), "源文件还在原处");
        assert!(!target.exists(), "刚落位的目标被拆掉了");
    }

    /// 回滚本身也失败（目标删不掉）：报「两处各一份」，点名两处路径，绝不回成功
    #[test]
    fn a_failed_rollback_reports_both_copies() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let source = dir.path().join("源.wemd");
        let target = dir.path().join("目标.wemd");
        std::fs::write(&source, b"content").expect("写源文件");
        // 目标是个目录：remove_file 删不掉它（Windows 与 Unix 都失败）
        std::fs::create_dir(&target).expect("建占位目录");

        let error = rollback_move(
            &source,
            &target,
            std::io::Error::new(std::io::ErrorKind::PermissionDenied, "被占用"),
        );
        let text = error.to_string();
        assert!(
            text.contains("源和知识库里各有一份同名文件（同一内容），请联系处理"),
            "{text}"
        );
        assert!(text.contains(&source.display().to_string()), "{text}");
        assert!(text.contains(&target.display().to_string()), "{text}");
    }

    /// 跨盘：改名跨不了盘，拷进目标目录的临时文件再不可覆盖地落位，删源后旧文件不在
    #[test]
    fn a_cross_device_move_copies_to_the_target_and_removes_the_source() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let source = dir.path().join("源.wemd");
        let target = dir.path().join("目标.wemd");
        std::fs::write(&source, b"content").expect("写源文件");

        move_file_with(
            &source,
            &target,
            |_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::CrossesDevices,
                    "跨盘",
                ))
            },
            |path| std::fs::remove_file(path),
        )
        .expect("跨盘拷贝、落位、删源");
        assert!(!source.exists(), "源删掉了");
        assert_eq!(std::fs::read(&target).expect("读目标"), b"content");
    }

    /// 跨盘落位之后删源失败：拆掉刚落位的目标回滚，源还在原处，错误写明没移成
    #[test]
    fn a_cross_device_move_whose_source_cannot_be_removed_rolls_back() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let source = dir.path().join("源.wemd");
        let target = dir.path().join("目标.wemd");
        std::fs::write(&source, b"content").expect("写源文件");

        let error = move_file_with(
            &source,
            &target,
            |_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::CrossesDevices,
                    "跨盘",
                ))
            },
            |_| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "被占用",
                ))
            },
        )
        .expect_err("删源失败不算移成");
        assert!(
            error.to_string().contains("源文件被占用，没移成"),
            "{error}"
        );
        assert_eq!(std::fs::read(&source).expect("读源"), b"content");
        assert!(!target.exists(), "刚落位的目标被拆掉");
    }

    /// 同盘改名以外的失败不当作跨盘：不拷副本，源留在原处
    #[test]
    fn a_move_that_fails_for_another_reason_leaves_the_source_alone() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let source = dir.path().join("源.wemd");
        let target = dir.path().join("目标.wemd");
        std::fs::write(&source, b"content").expect("写源文件");

        let error = move_file_with(
            &source,
            &target,
            |_, _| {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "无权限",
                ))
            },
            |_| panic!("不该走到删源"),
        )
        .expect_err("改名失败");
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(source.is_file(), "源还在原处");
        assert!(!target.exists());
    }
}
