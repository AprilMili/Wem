//! 每个接口方法一个用例入口：按句柄找到工作空间，做这件事，把该发的变更发出去。

use std::path::{Path, PathBuf};
use std::sync::Arc;

use wem_knowledge::editing::{self, BlockChange, OpError, Position};
use wem_knowledge::index::{DocEntry, SearchHit};
use wem_knowledge::tree::{BlockNode, DocTree};
use wem_knowledge::workspace::{
    AssetsPutResult, BlockLookup, DiscoveredWorkspace, DocumentSnapshot, Scan, discover,
};

use super::UseCaseError;
use super::knowledge_event::KnowledgeEvent;
use super::watch::announce_scan;
use super::workspaces::{Knowledge, OpenWorkspace};

/// 搜正文缺省回多少条：一屏结果十到二十条，五十条已经要翻好几屏，再多用户也翻不动。
/// 给少了小仓库里搜到的全在屏外；真要更多由调用方传 limit，上限 SEARCH_LIMIT 兜
const DEFAULT_SEARCH_LIMIT: usize = 50;

/// 只认「不在知识库里的路径」的入口：被拒时说要走哪条路，因入口而异
enum SingleFileAction {
    OpenFile,
    SaveFile,
    Collect,
}

impl Knowledge {
    /// 按句柄要一个打开着的工作空间。句柄对不上是这个工作空间没有打开，
    /// 比如它已经被关掉。
    fn require(&self, handle: &str) -> Result<Arc<OpenWorkspace>, UseCaseError> {
        self.opened(handle)
            .ok_or_else(|| UseCaseError::NotFound(format!("没有打开句柄是 {handle} 的工作空间")))
    }

    // ─── 发现与单文件 ───

    /// 一个文件夹的树里全部带 `.wem` 的子文件夹，按路径排。只读，不打开它们。
    pub(crate) fn discover(&self, root: &Path) -> Result<Vec<DiscoveredWorkspace>, UseCaseError> {
        Ok(discover(root)?)
    }

    /// 打开一篇不在知识库里的文档：按路径读包，不查索引。落在任何打开着的知识库根里的
    /// 路径不收（见 refuse_in_workspace）。
    pub(crate) fn open_file(&self, path: &Path) -> Result<DocumentSnapshot, UseCaseError> {
        self.refuse_in_workspace(path, SingleFileAction::OpenFile)?;
        Ok(wem_knowledge::standalone::open(path)?)
    }

    /// 保存一篇不在知识库里的文档：整棵树写回原文件，版本对不上就拒绝。version 必带。
    pub(crate) fn save_file(
        &self,
        path: &Path,
        document: DocTree,
        version: &str,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        self.refuse_in_workspace(path, SingleFileAction::SaveFile)?;
        Ok(wem_knowledge::standalone::save(path, document, version)?)
    }

    /// 收录一篇不在知识库里的文档：把文件移进一个工作空间的文件夹，扫一遍收进索引。
    ///
    /// 已经在任何一个打开着的知识库根里的文件不收：搬它只是把它从原处挪走。包打不开、
    /// 树不合规则、块 ID 和目标索引撞了，也都是文件还在原处时拒（见 Workspace::collect）。
    pub(crate) fn collect_document(
        &self,
        handle: &str,
        folder: &str,
        source: &Path,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        self.refuse_in_workspace(source, SingleFileAction::Collect)?;
        let opened = self.require(handle)?;
        let (snapshot, scan) = opened.edit(
            |workspace| -> Result<(DocumentSnapshot, Scan), UseCaseError> {
                let (snapshot, path) = workspace.collect(folder, source)?;
                // 收进来就扫一遍：不等监听的防抖，收录返回时它已经在索引里了。扫不动时
                // 文件已经搬进来了：错误里得写清它现在在哪，不能只说一句失败
                let scan = workspace.scan().map_err(|error| {
                    UseCaseError::Internal(format!(
                        "{path} 已经移进知识库，但没进索引（下一遍扫描会再收它）: {error}"
                    ))
                })?;
                Ok((snapshot, scan))
            },
        )?;
        announce_scan(scan, &self.events, handle);
        Ok(snapshot)
    }

    /// 这个路径落在哪个打开着的知识库根里（不在任何一个里是 None）。
    ///
    /// 先按词法比（路径可能还不存在）；文件在的话，再把 canonicalize 之后的真实位置也比
    /// 一遍——指向知识库里的符号链接从外面看不在根里，写进去却改的是库里的文件。
    fn containing_workspace(&self, path: &Path) -> Option<PathBuf> {
        let mut targets = vec![path.to_path_buf()];
        if let Ok(real) = std::fs::canonicalize(path) {
            targets.push(wem_layout::strip_verbatim(&real));
        }
        self.roots().into_iter().find(|root| {
            targets
                .iter()
                .any(|target| wem_layout::contained_path(root, target).is_ok())
        })
    }

    /// 知识库里的文档不归单文件接口和收录管：库里那篇要带着句柄和版本号走文档接口（索引、
    /// 块 ID 唯一、工作空间的锁都在那条路上）。走到这里多半是收录之后还开着的旧标签
    fn refuse_in_workspace(
        &self,
        path: &Path,
        action: SingleFileAction,
    ) -> Result<(), UseCaseError> {
        let Some(root) = self.containing_workspace(path) else {
            return Ok(());
        };
        let next = match action {
            SingleFileAction::OpenFile | SingleFileAction::SaveFile => {
                "按文档接口（documents.get / blocks.*）处理它"
            }
            SingleFileAction::Collect => "不用再收录",
        };
        Err(UseCaseError::BadRequest(format!(
            "{} 已经在知识库 {} 里了，{next}",
            path.display(),
            root.display()
        )))
    }

    // ─── 文档 ───

    /// 工作空间里有哪些文档。只碰索引，不等改文档的锁。
    pub(crate) fn list_documents(&self, handle: &str) -> Result<Vec<DocEntry>, UseCaseError> {
        Ok(self.require(handle)?.read().index().docs()?)
    }

    // ─── 文件夹 ───

    /// 工作空间里的全部文件夹，含空目录。只读目录树，不等改文档的锁。
    pub(crate) fn list_folders(&self, handle: &str) -> Result<Vec<String>, UseCaseError> {
        Ok(self.require(handle)?.read().folders()?)
    }

    /// 在工作空间里建一个文件夹。
    pub(crate) fn create_folder(&self, handle: &str, path: &str) -> Result<(), UseCaseError> {
        self.require(handle)?
            .edit(|workspace| workspace.create_folder(path))?;
        Ok(())
    }

    /// 删一个空文件夹。
    pub(crate) fn delete_folder(&self, handle: &str, path: &str) -> Result<(), UseCaseError> {
        self.require(handle)?
            .edit(|workspace| workspace.delete_folder(path))?;
        Ok(())
    }

    /// 打开一篇文档：整棵树和它此刻的版本号。
    pub(crate) fn document(
        &self,
        handle: &str,
        doc_id: &str,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        Ok(self
            .require(handle)?
            .edit(|workspace| workspace.open_document(doc_id))?)
    }

    /// 新建一篇文档，告诉大家它出现了。
    pub(crate) fn create_document(
        &self,
        handle: &str,
        folder: &str,
        title: &str,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        let created = self
            .require(handle)?
            .edit(|workspace| workspace.create(folder, title))?;
        self.announce(KnowledgeEvent::Changed {
            workspace: handle.to_string(),
            doc_id: created.document.id.clone(),
        });
        Ok(created)
    }

    /// 改一篇文档的标题，或者把它挪到另一个已经存在的文件夹。文档的 ID 不变。
    pub(crate) fn rename_document(
        &self,
        handle: &str,
        doc_id: &str,
        version: Option<&str>,
        title: &str,
        folder: Option<&str>,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        let opened = self
            .require(handle)?
            .edit(|workspace| workspace.rename(doc_id, version, title, folder))?;
        self.announce(KnowledgeEvent::Changed {
            workspace: handle.to_string(),
            doc_id: doc_id.to_string(),
        });
        Ok(opened)
    }

    // ─── 块操作 ───

    pub(crate) fn insert_block(
        &self,
        handle: &str,
        doc_id: &str,
        version: Option<&str>,
        at: Position,
        block: BlockNode,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        self.edit_block(handle, doc_id, version, |tree| {
            editing::insert(tree, at, block)
        })
    }

    /// 一次插一批块：整批排在同一个位置，一次存盘、一次进索引、一条变更通知。
    /// 空批算参数不对：一次至少插一个块
    pub(crate) fn insert_blocks(
        &self,
        handle: &str,
        doc_id: &str,
        version: Option<&str>,
        at: Position,
        blocks: Vec<BlockNode>,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        if blocks.is_empty() {
            return Err(UseCaseError::BadRequest(
                "blocks 不能为空：一次至少插一个块".to_string(),
            ));
        }
        self.edit_block(handle, doc_id, version, |tree| {
            editing::insert_many(tree, at, blocks)
        })
    }

    pub(crate) fn update_block(
        &self,
        handle: &str,
        doc_id: &str,
        version: Option<&str>,
        block_id: &str,
        change: BlockChange,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        self.edit_block(handle, doc_id, version, |tree| {
            editing::update(tree, block_id, change)
        })
    }

    pub(crate) fn move_block(
        &self,
        handle: &str,
        doc_id: &str,
        version: Option<&str>,
        block_id: &str,
        to: Position,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        self.edit_block(handle, doc_id, version, |tree| {
            editing::move_node(tree, block_id, to)
        })
    }

    pub(crate) fn delete_block(
        &self,
        handle: &str,
        doc_id: &str,
        version: Option<&str>,
        block_id: &str,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        self.edit_block(handle, doc_id, version, |tree| {
            editing::delete(tree, block_id)
        })
    }

    fn edit_block(
        &self,
        handle: &str,
        doc_id: &str,
        version: Option<&str>,
        operation: impl FnOnce(&mut DocTree) -> Result<(), OpError>,
    ) -> Result<DocumentSnapshot, UseCaseError> {
        let opened = self
            .require(handle)?
            .edit(|workspace| workspace.edit(doc_id, version, operation))?;
        self.announce(KnowledgeEvent::Changed {
            workspace: handle.to_string(),
            doc_id: doc_id.to_string(),
        });
        Ok(opened)
    }

    // ─── 只读查询 ───

    /// 搜正文。只碰索引，不等改文档的锁。
    /// 缺省走 DEFAULT_SEARCH_LIMIT；上限 SEARCH_LIMIT 由 IndexStore::search 开头钳
    pub(crate) fn search_blocks(
        &self,
        handle: &str,
        query: &str,
        doc_id: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Vec<SearchHit>, UseCaseError> {
        let limit = limit.unwrap_or(DEFAULT_SEARCH_LIMIT);
        Ok(self
            .require(handle)?
            .read()
            .index()
            .search(query, doc_id, limit)?)
    }

    /// 按块 ID 取块本身，连子块一起。只碰索引和读文件。
    pub(crate) fn lookup_blocks(
        &self,
        handle: &str,
        block_ids: &[String],
    ) -> Result<Vec<BlockLookup>, UseCaseError> {
        Ok(self.require(handle)?.read().lookup(block_ids)?)
    }

    // ─── 资源 ───

    /// 把一份资源放进文档的包里，交回资源 ID 和这一版文档。
    pub(crate) fn put_asset(
        &self,
        handle: &str,
        doc_id: &str,
        version: Option<&str>,
        bytes: Vec<u8>,
        mime: Option<&str>,
    ) -> Result<AssetsPutResult, UseCaseError> {
        let put = self
            .require(handle)?
            .edit(|workspace| workspace.put_asset(doc_id, version, bytes, mime))?;
        self.announce(KnowledgeEvent::Changed {
            workspace: handle.to_string(),
            doc_id: doc_id.to_string(),
        });
        Ok(put)
    }

    /// 取一份资源的字节和它的类型。只读，不占改文档的锁。
    pub(crate) fn asset(
        &self,
        handle: &str,
        doc_id: &str,
        asset_id: &str,
    ) -> Result<(String, Vec<u8>), UseCaseError> {
        let asset = self.require(handle)?.read().asset(doc_id, asset_id)?;
        Ok((asset.mime().to_string(), asset.bytes))
    }
}
