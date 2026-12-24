//! 索引库的句柄：包着 wem-db 的 SqliteDb，把存储层的错误翻成 IndexError。
//! 表、SQL、行类型都在 wem-db。

use std::path::Path;

use wem_db::{DbInitError, DocRows, RepoError, SqliteDb};

use super::tokens;
pub use wem_db::{DocEntry, FileFacts, SEARCH_LIMIT, SearchHit};

// ─── 块 ID 冲突 ──────────────────────────────────────────────────

/// 块在哪篇文档里：文档 ID 永远有，路径知道才给（索引里没登记那篇的路径时只有 ID）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockRef {
    pub doc_id: String,
    pub path: Option<String>,
}

/// 给人看的那一面：有路径打路径，没有打文档 ID
impl std::fmt::Display for BlockRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.path.as_deref().unwrap_or(&self.doc_id))
    }
}

/// 同一个块 ID 出现在两篇文档里。`doc` 是这次要写进去的那篇，`owner` 是索引里已经
/// 占着这个块 ID 的那篇。块 ID 在工作空间里唯一（反查「这个块在哪篇文档里」靠它）
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "文档 {doc} 里的块 {block_id} 和 {owner} 里已有的块撞了 ID，同一个工作空间里块 ID 不能重复"
)]
pub struct BlockConflict {
    pub block_id: String,
    pub doc: BlockRef,
    pub owner: BlockRef,
}

// ─── 错误 ────────────────────────────────────────────────────────

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("索引库操作失败: {0}")]
    Store(#[source] RepoError),
    /// 后写的那一篇没有进索引
    #[error(transparent)]
    BlockConflict(#[from] BlockConflict),
}

impl From<RepoError> for IndexError {
    fn from(source: RepoError) -> Self {
        match source {
            RepoError::DuplicateBlock {
                block_id,
                doc_id,
                doc_path,
                owner_id,
                owner_path,
            } => Self::BlockConflict(BlockConflict {
                block_id,
                doc: BlockRef {
                    doc_id,
                    path: Some(doc_path),
                },
                owner: BlockRef {
                    doc_id: owner_id,
                    path: owner_path,
                },
            }),
            other => Self::Store(other),
        }
    }
}

// ─── 索引库 ──────────────────────────────────────────────────────

/// 一个工作空间的索引库。再开一份得到的是另一个句柄，读写各自在自己的连接上排队。
pub struct IndexStore(SqliteDb);

impl IndexStore {
    /// 打开一个索引库文件。表不在这里就建，表结构的版本对不上就清空。
    /// 每个工作空间一份，放在它自己的 .wem 里。
    pub fn open_file(path: &Path) -> Result<Self, DbInitError> {
        Ok(Self(wem_db::open_knowledge_index(path)?))
    }

    // ─── 写 ──────────────────────────────────────────────────────

    pub fn replace(&self, doc: &DocRows, path: &str, file: FileFacts) -> Result<(), IndexError> {
        self.0.replace_doc(doc, path, file)?;
        Ok(())
    }

    /// 文件换了路径，或者只是在原来的路径上重新存了一次，索引行不用变：
    /// 只更新路径、时间和大小。下一次扫描看到事实一致，就不会再打开它。
    pub fn relocate(&self, doc_id: &str, path: &str, file: FileFacts) -> Result<(), IndexError> {
        self.0.relocate_doc(doc_id, path, file)?;
        Ok(())
    }

    /// 一篇文档从工作空间里消失了，删掉它的全部行。
    pub fn remove(&self, doc_id: &str) -> Result<(), IndexError> {
        self.0.remove_doc(doc_id)?;
        Ok(())
    }

    // ─── 读 ──────────────────────────────────────────────────────

    pub fn doc_by_path(&self, path: &str) -> Result<Option<DocEntry>, IndexError> {
        Ok(self.0.doc_by_path(path)?)
    }

    pub fn doc_of_block(&self, block_id: &str) -> Result<Option<String>, IndexError> {
        Ok(self.0.doc_of_block(block_id)?)
    }

    /// 按文档 ID 找它在哪个文件里。文件改名或移动之后，靠它认出这是原来那一篇。
    pub fn doc_by_id(&self, doc_id: &str) -> Result<Option<DocEntry>, IndexError> {
        Ok(self.0.doc_by_id(doc_id)?)
    }

    /// 工作空间里的全部文档，按路径排。
    pub fn docs(&self) -> Result<Vec<DocEntry>, IndexError> {
        Ok(self.0.docs()?)
    }

    /// 哪些块的正文里出现过某个词。doc 给了就只搜那一篇。
    ///
    /// 按词元找和按子串找两条路都走，结果并集：查询串和正文一样先切成词元，按词找
    ///（相邻词元要挨着，末词可以只匹配开头）；切完只有一个汉字、或者切不出词元的查询
    /// 直接只按子串找——它多半嵌在别的词里，按词匹配靠不住。两路不能只留一条：切法随
    /// 上下文变，一篇按词元命中不代表另一篇不按子串命中。
    ///
    /// 条数在这里就钳到 [1, SEARCH_LIMIT]（协议写的上限）：两路和并集都用钳过的值，
    /// 否则两路各自按大数取回的并集能超过上限。
    pub fn search(
        &self,
        query: &str,
        doc: Option<&str>,
        limit: usize,
    ) -> Result<Vec<SearchHit>, IndexError> {
        let limit = limit.clamp(1, SEARCH_LIMIT);
        let needle = query.trim();
        if needle.is_empty() {
            return Ok(Vec::new());
        }
        let words = tokens::of(needle);
        let by_text = self.0.search_text(needle, doc, limit)?;
        if words.is_empty() || tokens::is_single_han(&words) {
            return Ok(by_text);
        }
        let by_word = self.0.search_phrase(&tokens::phrase(&words), doc, limit)?;
        Ok(merged(by_word, by_text, limit))
    }
}

/// 两路命中的并集：按 (doc_id, block_id) 去重、按同一对键排，条数按 limit 截
///（limit 已由 search 钳到 [1, SEARCH_LIMIT]）。
///
/// 两路各自已经按同一对键排好、并截到最多 limit 条，所以并集的前 limit 条一定在这
/// 两份里：某一路的第 limit+1 条前面已经有 limit 条比它小，排不进并集的前 limit 条。
fn merged(
    mut by_word: Vec<SearchHit>,
    mut by_text: Vec<SearchHit>,
    limit: usize,
) -> Vec<SearchHit> {
    by_word.append(&mut by_text);
    by_word.sort_by(|a, b| {
        a.doc_id
            .cmp(&b.doc_id)
            .then_with(|| a.block_id.cmp(&b.block_id))
    });
    by_word.dedup_by(|a, b| a.doc_id == b.doc_id && a.block_id == b.block_id);
    by_word.truncate(limit);
    by_word
}
