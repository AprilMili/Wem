//! 知识索引的 SQL：按篇替换，回答四个问题。
//!
//! 写只有一个入口：按篇替换。先删这篇的旧行，再插新行，一个事务，中途失败时旧行保留。
//! 索引可能比工作空间晚一步，但不能错一步。读的一方拿不准时以包为准，错了就重建。

use rusqlite::{Connection, OptionalExtension, params};

use crate::RepoError;
use crate::rows::{BlockRow, DocEntry, DocRows, FileFacts, SearchHit};

/// 一次搜索最多回这么多条。再多也没有人往下翻，要更少就把词写具体。
pub const SEARCH_LIMIT: usize = 200;

const DOC_COLUMNS: &str = "doc_id, path, title, entry_hash, mtime_ms, size";

/// 按篇替换索引行，同时记下它在哪个文件里。同一路径上原来是别的文档时，那一篇的行一并让位
pub(super) fn replace_doc(
    conn: &Connection,
    doc: &DocRows,
    path: &str,
    file: FileFacts,
) -> Result<(), RepoError> {
    let tx = conn.unchecked_transaction()?;
    displace_at_path(&tx, path, &doc.doc_id)?;
    delete_doc(&tx, &doc.doc_id)?;

    tx.execute(
        "INSERT INTO index_docs (doc_id, path, title, entry_hash, mtime_ms, size)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            doc.doc_id,
            path,
            doc.title,
            doc.content_hash,
            file.mtime_ms,
            file.size,
        ],
    )?;
    for block in &doc.blocks {
        insert_block(&tx, doc, path, block)?;
    }
    for reference in &doc.refs {
        tx.execute(
            "INSERT INTO index_refs (target_id, kind, from_block, doc_id)
                 VALUES (?1, ?2, ?3, ?4)",
            params![
                reference.target,
                reference.kind.as_str(),
                reference.from,
                doc.doc_id
            ],
        )?;
    }
    for entry in &doc.search {
        tx.execute(
            "INSERT INTO index_fts (block_id, doc_id, tokens, body) VALUES (?1, ?2, ?3, ?4)",
            params![entry.block_id, doc.doc_id, entry.tokens, entry.body],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// 插一行块。主键冲突就是另一个文档里已经有这个块 ID：趁它那一行还在库里，查出它在
/// 哪篇文档里，翻成两边都有名字的错误；别的原因照原样报。
fn insert_block(
    conn: &Connection,
    doc: &DocRows,
    path: &str,
    block: &BlockRow,
) -> Result<(), RepoError> {
    let inserted = conn.execute(
        "INSERT INTO index_blocks (block_id, doc_id, parent_id, df, depth, block_type, props)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            block.block_id,
            doc.doc_id,
            block.parent_id,
            block.df,
            block.depth,
            block.block_type,
            block.props,
        ],
    );
    match inserted {
        Ok(_) => Ok(()),
        Err(error) if is_constraint_violation(&error) => {
            match owner_of_block(conn, &block.block_id)? {
                // 同一篇里自己重复的块 ID 不该走到这里（知识库那边校验过）；真碰上了
                // 不是「和别的文档撞了」，按原来的存储错误报
                Some((owner_id, owner_path)) if owner_id != doc.doc_id => {
                    Err(RepoError::DuplicateBlock {
                        block_id: block.block_id.clone(),
                        doc_id: doc.doc_id.clone(),
                        doc_path: path.to_string(),
                        owner_id,
                        owner_path,
                    })
                }
                _ => Err(error.into()),
            }
        }
        Err(error) => Err(error.into()),
    }
}

fn is_constraint_violation(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(code, _)
            if code.code == rusqlite::ErrorCode::ConstraintViolation
    )
}

/// 索引里已经占着这个块 ID 的那篇文档：文档 ID，和它登记的路径（没登记时是 None）
fn owner_of_block(
    conn: &Connection,
    block_id: &str,
) -> rusqlite::Result<Option<(String, Option<String>)>> {
    Ok(conn
        .query_row(
            "SELECT b.doc_id, d.path
             FROM index_blocks b LEFT JOIN index_docs d ON d.doc_id = b.doc_id
             WHERE b.block_id = ?1",
            [block_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

/// 文件换了路径，或者只是在原来的路径上重新存了一次：只更新路径、时间和大小。
/// 目标路径上原来是别的文档时，那一篇让位
pub(super) fn relocate_doc(
    conn: &Connection,
    doc_id: &str,
    path: &str,
    file: FileFacts,
) -> Result<(), RepoError> {
    let tx = conn.unchecked_transaction()?;
    displace_at_path(&tx, path, doc_id)?;
    tx.execute(
        "UPDATE index_docs SET path = ?2, mtime_ms = ?3, size = ?4 WHERE doc_id = ?1",
        params![doc_id, path, file.mtime_ms, file.size],
    )?;
    tx.commit()?;
    Ok(())
}

/// 一条路径只住一篇文档：占着 path 的那一篇如果不是 doc_id，它的全部行让位
fn displace_at_path(conn: &Connection, path: &str, doc_id: &str) -> rusqlite::Result<()> {
    let displaced: Option<String> = conn
        .query_row(
            "SELECT doc_id FROM index_docs WHERE path = ?1 AND doc_id <> ?2",
            params![path, doc_id],
            |row| row.get(0),
        )
        .optional()?;
    match displaced.as_deref() {
        Some(other) => delete_doc(conn, other),
        None => Ok(()),
    }
}

/// 一篇文档从工作空间里消失了，删掉它的全部行
pub(super) fn remove_doc(conn: &Connection, doc_id: &str) -> Result<(), RepoError> {
    let tx = conn.unchecked_transaction()?;
    delete_doc(&tx, doc_id)?;
    tx.commit()?;
    Ok(())
}

/// 删掉一篇文档的全部行
fn delete_doc(conn: &Connection, doc_id: &str) -> rusqlite::Result<()> {
    conn.execute("DELETE FROM index_fts WHERE doc_id = ?1", [doc_id])?;
    conn.execute("DELETE FROM index_refs WHERE doc_id = ?1", [doc_id])?;
    conn.execute("DELETE FROM index_blocks WHERE doc_id = ?1", [doc_id])?;
    conn.execute("DELETE FROM index_docs WHERE doc_id = ?1", [doc_id])?;
    Ok(())
}

/// 清空全部索引行。表留着，版本号也留着
pub(super) fn clear(conn: &Connection) -> Result<(), RepoError> {
    for sql in [
        "DELETE FROM index_docs;",
        "DELETE FROM index_blocks;",
        "DELETE FROM index_refs;",
        "DELETE FROM index_fts;",
    ] {
        conn.execute_batch(sql)?;
    }
    Ok(())
}

pub(super) fn doc_by_path(conn: &Connection, path: &str) -> Result<Option<DocEntry>, RepoError> {
    Ok(conn
        .query_row(
            &format!("SELECT {DOC_COLUMNS} FROM index_docs WHERE path = ?1"),
            [path],
            doc_info,
        )
        .optional()?)
}

pub(super) fn doc_of_block(conn: &Connection, block_id: &str) -> Result<Option<String>, RepoError> {
    Ok(conn
        .query_row(
            "SELECT doc_id FROM index_blocks WHERE block_id = ?1",
            [block_id],
            |row| row.get(0),
        )
        .optional()?)
}

/// 按文档 ID 找它在哪个文件里。文件改名或移动之后，靠它认出这是原来那一篇
pub(super) fn doc_by_id(conn: &Connection, doc_id: &str) -> Result<Option<DocEntry>, RepoError> {
    Ok(conn
        .query_row(
            &format!("SELECT {DOC_COLUMNS} FROM index_docs WHERE doc_id = ?1"),
            [doc_id],
            doc_info,
        )
        .optional()?)
}

pub(super) fn docs(conn: &Connection) -> Result<Vec<DocEntry>, RepoError> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {DOC_COLUMNS} FROM index_docs ORDER BY path"
    ))?;
    let rows = stmt.query_map([], doc_info)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 哪些块里出现过 phrase 这个词元短语。phrase 是全文索引的 MATCH 串，切词和拼短语在
/// 知识库那边做完，这里只管按词找。doc 给了就只搜那一篇。limit 超过上限的按上限算。
pub(super) fn search_phrase(
    conn: &Connection,
    phrase: &str,
    doc: Option<&str>,
    limit: usize,
) -> Result<Vec<SearchHit>, RepoError> {
    if phrase.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT block_id, doc_id, body FROM index_fts
             WHERE index_fts MATCH ?1 AND (?2 IS NULL OR doc_id = ?2)
             ORDER BY doc_id, block_id
             LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![phrase, doc, clamp_limit(limit)], hit)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 哪些块的正文里出现过 needle 这段字。doc 给了就只搜那一篇。limit 超过上限的按上限算。
pub(super) fn search_text(
    conn: &Connection,
    needle: &str,
    doc: Option<&str>,
    limit: usize,
) -> Result<Vec<SearchHit>, RepoError> {
    if needle.is_empty() {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(
        "SELECT block_id, doc_id, body FROM index_fts
             WHERE instr(body, ?1) > 0 AND (?2 IS NULL OR doc_id = ?2)
             ORDER BY doc_id, block_id
             LIMIT ?3",
    )?;
    let rows = stmt.query_map(params![needle, doc, clamp_limit(limit)], hit)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

/// 一次搜索最多回这么多条
fn clamp_limit(limit: usize) -> u32 {
    limit.clamp(1, SEARCH_LIMIT) as u32
}

fn hit(row: &rusqlite::Row<'_>) -> rusqlite::Result<SearchHit> {
    Ok(SearchHit {
        block_id: row.get(0)?,
        doc_id: row.get(1)?,
        body: row.get(2)?,
    })
}

fn doc_info(row: &rusqlite::Row<'_>) -> rusqlite::Result<DocEntry> {
    Ok(DocEntry {
        doc_id: row.get(0)?,
        path: row.get(1)?,
        title: row.get(2)?,
        entry_hash: row.get(3)?,
        mtime_ms: row.get(4)?,
        size: row.get(5)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rows::{BlockRow, RefKind, RefRow, SearchRow};
    use crate::{Db, RepoError};

    const FILE: FileFacts = FileFacts {
        mtime_ms: 1_000,
        size: 42,
    };

    fn open() -> Db {
        crate::open_memory_knowledge_index()
    }

    /// 一篇文档的索引行：一个标题块、一个段落块；段落指向 target；段落的正文进全文检索。
    /// 词元手切（切词在知识库那边做）：工具系统的 design 笔记 {suffix}。suffix 用来造出
    /// 另一组块，模拟同一篇文档改过之后的样子。
    fn rows(doc_id: &str, title: &str, suffix: &str) -> DocRows {
        let body = format!("工具系统的 design 笔记 {suffix}");
        DocRows {
            doc_id: doc_id.to_string(),
            title: title.to_string(),
            content_hash: suffix.repeat(32),
            blocks: vec![
                BlockRow {
                    block_id: format!("{doc_id}-h{suffix}"),
                    parent_id: None,
                    df: 0,
                    depth: 0,
                    block_type: "heading".to_string(),
                    props: "{}".to_string(),
                },
                BlockRow {
                    block_id: format!("{doc_id}-p{suffix}"),
                    parent_id: None,
                    df: 1,
                    depth: 0,
                    block_type: "paragraph".to_string(),
                    props: "{}".to_string(),
                },
            ],
            refs: vec![RefRow {
                target: "target".to_string(),
                kind: RefKind::Doc,
                from: format!("{doc_id}-p{suffix}"),
            }],
            search: vec![SearchRow {
                block_id: format!("{doc_id}-p{suffix}"),
                tokens: format!("工具 系统 的 design 笔记 {suffix}"),
                body,
            }],
        }
    }

    /// 一个词元短语的 MATCH 串，末词按前缀匹配
    fn phrase(words: &str) -> String {
        format!("\"{words}\"*")
    }

    #[test]
    fn rows_come_back_as_they_were_written() {
        let store = open();
        let doc = rows("a", "甲", "1");
        store.replace_doc(&doc, "notes/a.wemd", FILE).unwrap();

        assert_eq!(
            store.doc_by_path("notes/a.wemd").unwrap(),
            Some(DocEntry {
                doc_id: "a".to_string(),
                path: "notes/a.wemd".to_string(),
                title: "甲".to_string(),
                entry_hash: "1".repeat(32),
                mtime_ms: 1_000,
                size: 42,
            })
        );
        assert_eq!(store.docs().unwrap().len(), 1);
        assert_eq!(store.doc_of_block("a-p1").unwrap().as_deref(), Some("a"));
        assert_eq!(store.doc_by_id("a").unwrap().unwrap().path, "notes/a.wemd");
        assert_eq!(store.doc_by_id("没有这篇").unwrap(), None);
        for words in [
            "工具",
            "工具 系统",
            "design",
            "Design",
            "笔记",
            "design 笔记",
        ] {
            let hits = store.search_phrase(&phrase(words), None, 50).unwrap();
            assert_eq!(
                hits,
                vec![SearchHit {
                    block_id: "a-p1".to_string(),
                    doc_id: "a".to_string(),
                    body: "工具系统的 design 笔记 1".to_string(),
                }],
                "按词搜「{words}」应命中那一段"
            );
        }
        for needle in ["工具", "工具系", "design 笔记", "的 design", "笔记 1"] {
            assert_eq!(
                store.search_text(needle, None, 50).unwrap().len(),
                1,
                "按子串搜「{needle}」应命中那一段"
            );
        }
        assert!(
            store.search_phrase("", None, 50).unwrap().is_empty(),
            "空的 MATCH 串不查"
        );
        assert!(
            store.search_text("", None, 50).unwrap().is_empty(),
            "空的子串不查"
        );
        assert!(
            store
                .search_phrase(&phrase("没有这个词"), None, 50)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .search_text("没有这个词", None, 50)
                .unwrap()
                .is_empty()
        );

        store
            .replace_doc(&rows("b", "乙", "2"), "notes/b.wemd", FILE)
            .unwrap();
        let hits = store.search_phrase(&phrase("工具"), Some("b"), 50).unwrap();
        assert_eq!(hits.len(), 1, "可以只搜一篇");
        assert_eq!(hits[0].doc_id, "b");
        assert_eq!(
            store.search_phrase(&phrase("工具"), None, 1).unwrap().len(),
            1,
            "条数有上限"
        );
        assert_eq!(
            store.search_phrase(&phrase("工具"), None, 0).unwrap().len(),
            1,
            "上限给 0 也按一条算"
        );
        assert_eq!(
            store
                .search_phrase(&phrase("工具"), None, 50)
                .unwrap()
                .len(),
            2,
            "两篇都命中"
        );
        assert_eq!(
            store.search_text("工具", None, 50).unwrap().len(),
            2,
            "按子串搜也有两篇"
        );
    }

    /// 短语里的词元要挨着；最后一个词元按前缀匹配，前面的词元只认整个词
    #[test]
    fn a_phrase_matches_adjacent_words_and_only_the_last_one_by_prefix() {
        let store = open();
        store
            .replace_doc(&rows("a", "甲", "1"), "a.wemd", FILE)
            .unwrap();
        for words in ["工具 系统", "的 design", "design 笔记", "笔记 1"] {
            assert_eq!(
                store.search_phrase(&phrase(words), None, 50).unwrap().len(),
                1,
                "相邻的「{words}」命中"
            );
        }
        for words in ["系统 工具", "工具 的", "工 系统", "具", "笔记 1 工具"] {
            assert!(
                store
                    .search_phrase(&phrase(words), None, 50)
                    .unwrap()
                    .is_empty(),
                "「{words}」不该命中"
            );
        }
        for words in ["工", "笔", "笔记", "笔记 1"] {
            assert_eq!(
                store.search_phrase(&phrase(words), None, 50).unwrap().len(),
                1,
                "末词「{words}」按前缀命中"
            );
        }
    }

    /// 全文表的 block_id 和 doc_id 不参与索引：搜一个块的 ID 不该命中它
    #[test]
    fn block_and_doc_ids_are_not_searchable() {
        let store = open();
        store
            .replace_doc(&rows("a", "甲", "1"), "a.wemd", FILE)
            .unwrap();
        for id in ["a-p1", "p1", "a"] {
            assert!(
                store
                    .search_phrase(&phrase(id), None, 50)
                    .unwrap()
                    .is_empty(),
                "按词搜 ID「{id}」"
            );
            assert!(
                store.search_text(id, None, 50).unwrap().is_empty(),
                "按子串搜 ID「{id}」"
            );
        }
        assert_eq!(
            store
                .search_phrase(&phrase("工具"), None, 50)
                .unwrap()
                .len(),
            1,
            "正文照常能搜到"
        );
    }

    /// 拼不出词的 MATCH 串（里面只有标点或干脆是空的）匹配不到任何一行，也不报错：
    /// 知识库过滤掉标点后仍可能撞上这种串，这里给它兜住
    #[test]
    fn a_phrase_with_no_words_matches_nothing() {
        let store = open();
        store
            .replace_doc(&rows("a", "甲", "1"), "a.wemd", FILE)
            .unwrap();
        for phrase in ["\"\"*", "\"\"", "\"，。\"*"] {
            let hits = store
                .search_phrase(phrase, None, 50)
                .unwrap_or_else(|error| panic!("MATCH 串「{phrase}」不该出错: {error}"));
            assert!(hits.is_empty(), "「{phrase}」里没有词，不该命中: {hits:?}");
        }
    }

    #[test]
    fn replacing_a_doc_drops_its_old_rows() {
        let store = open();
        store
            .replace_doc(&rows("a", "甲", "1"), "a.wemd", FILE)
            .unwrap();
        store
            .replace_doc(&rows("a", "甲改", "2"), "a.wemd", FILE)
            .unwrap();
        assert_eq!(store.doc_of_block("a-p1").unwrap(), None, "旧的块不在了");
        assert_eq!(store.doc_of_block("a-p2").unwrap().as_deref(), Some("a"));
        assert_eq!(store.docs().unwrap()[0].title, "甲改");
    }

    /// 两篇文档用了同一个块 ID：写不进去，原来那篇整篇不动；错误里点名这次要写的那篇、
    /// 占着块 ID 的那篇和块 ID 本身
    #[test]
    fn a_block_id_shared_with_another_doc_is_reported_with_both_names() {
        let store = open();
        store
            .replace_doc(&rows("a", "甲", "1"), "笔记/甲.wemd", FILE)
            .unwrap();
        let mut conflicting = rows("b", "乙", "2");
        conflicting.blocks[0].block_id = "a-h1".to_string();

        let error = store
            .replace_doc(&conflicting, "笔记/乙.wemd", FILE)
            .unwrap_err();
        assert!(
            matches!(
                &error,
                RepoError::DuplicateBlock {
                    block_id,
                    doc_id,
                    doc_path,
                    owner_id,
                    owner_path,
                } if block_id == "a-h1"
                    && doc_id == "b"
                    && doc_path == "笔记/乙.wemd"
                    && owner_id == "a"
                    && owner_path.as_deref() == Some("笔记/甲.wemd")
            ),
            "{error}"
        );
        assert_eq!(
            store
                .docs()
                .unwrap()
                .into_iter()
                .map(|doc| doc.doc_id)
                .collect::<Vec<_>>(),
            vec!["a".to_string()],
            "冲突的一篇整篇没写进去"
        );
        assert_eq!(store.doc_of_block("a-h1").unwrap().as_deref(), Some("a"));
        assert_eq!(store.doc_of_block("b-p2").unwrap(), None);
    }

    #[test]
    fn a_doc_can_be_removed_without_touching_its_neighbours() {
        let store = open();
        store
            .replace_doc(&rows("a", "甲", "1"), "a.wemd", FILE)
            .unwrap();
        store
            .replace_doc(&rows("b", "乙", "1"), "b.wemd", FILE)
            .unwrap();
        store.remove_doc("a").unwrap();
        let left: Vec<String> = store
            .docs()
            .unwrap()
            .into_iter()
            .map(|doc| doc.doc_id)
            .collect();
        assert_eq!(left, vec!["b".to_string()]);
        assert_eq!(store.doc_of_block("b-p1").unwrap().as_deref(), Some("b"));
        assert!(
            store
                .search_phrase(&phrase("工具"), None, 50)
                .unwrap()
                .iter()
                .all(|hit| hit.doc_id == "b")
        );
    }

    #[test]
    fn a_moved_file_is_relocated_without_reindexing() {
        let store = open();
        store
            .replace_doc(&rows("a", "甲", "1"), "a.wemd", FILE)
            .unwrap();
        store
            .relocate_doc(
                "a",
                "归档/a.wemd",
                FileFacts {
                    mtime_ms: 2_000,
                    size: 42,
                },
            )
            .unwrap();
        assert_eq!(store.doc_by_path("a.wemd").unwrap(), None);
        let moved = store.doc_by_path("归档/a.wemd").unwrap().unwrap();
        assert_eq!(moved.mtime_ms, 2_000);
        assert_eq!(moved.entry_hash, "1".repeat(32), "内容没变，哈希不动");
        assert_eq!(store.doc_of_block("a-p1").unwrap().as_deref(), Some("a"));
    }

    /// 挪到已经住着另一篇文档的路径上：那一篇让位，索引里一条路径只有一篇
    #[test]
    fn relocating_onto_an_occupied_path_displaces_the_other_doc() {
        let store = open();
        store
            .replace_doc(&rows("a", "甲", "1"), "a.wemd", FILE)
            .unwrap();
        store
            .replace_doc(&rows("b", "乙", "2"), "b.wemd", FILE)
            .unwrap();
        store.relocate_doc("a", "b.wemd", FILE).unwrap();
        assert_eq!(store.doc_by_path("a.wemd").unwrap(), None);
        assert_eq!(
            store.doc_by_path("b.wemd").unwrap().unwrap().doc_id,
            "a",
            "路径上是挪过来的那一篇"
        );
        assert_eq!(
            store.doc_of_block("b-p2").unwrap(),
            None,
            "被顶替的那一篇让位"
        );
        assert_eq!(store.doc_by_id("b").unwrap(), None);
    }

    #[test]
    fn one_path_holds_one_doc() {
        let store = open();
        store
            .replace_doc(&rows("a", "甲", "1"), "a.wemd", FILE)
            .unwrap();
        store
            .replace_doc(&rows("b", "乙", "1"), "a.wemd", FILE)
            .unwrap();
        assert_eq!(
            store.doc_of_block("a-p1").unwrap(),
            None,
            "被顶替的那一篇要让位"
        );
        let left: Vec<String> = store
            .docs()
            .unwrap()
            .into_iter()
            .map(|doc| doc.doc_id)
            .collect();
        assert_eq!(left, vec!["b".to_string()]);
    }

    /// 上个表结构版本（v3）写下的库：全文表只有 body 一列，正文整段进索引。打开时版本
    /// 对不上，旧行清空，表按新结构重建，之后按词元写进去的能按词搜到
    #[test]
    fn an_older_schema_is_emptied_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("index.sqlite");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE index_docs (doc_id TEXT PRIMARY KEY, path TEXT NOT NULL,
                     title TEXT NOT NULL DEFAULT '', entry_hash TEXT NOT NULL,
                     mtime_ms INTEGER NOT NULL, size INTEGER NOT NULL);
                 CREATE TABLE index_blocks (block_id TEXT PRIMARY KEY, doc_id TEXT NOT NULL,
                     parent_id TEXT, df INTEGER NOT NULL, depth INTEGER NOT NULL,
                     block_type TEXT NOT NULL, props TEXT NOT NULL DEFAULT '{}');
                 CREATE TABLE index_refs (target_id TEXT NOT NULL, kind TEXT NOT NULL,
                     from_block TEXT NOT NULL, doc_id TEXT NOT NULL);
                 CREATE VIRTUAL TABLE index_fts USING fts5(
                     block_id UNINDEXED, doc_id UNINDEXED, body, tokenize='unicode61'
                 );
                 CREATE TABLE index_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 INSERT INTO index_meta (key, value) VALUES ('schema_version', '3');
                 INSERT INTO index_docs VALUES ('a', 'a.wemd', '甲', 'h', 0, 0);
                 INSERT INTO index_fts (block_id, doc_id, body) VALUES ('a-p1', 'a', '旧结构的正文');",
            )
            .unwrap();
        }
        let store = crate::open_knowledge_index(&path).unwrap();
        assert!(store.docs().unwrap().is_empty(), "旧结构的行应被清空");
        store.with_connection(|conn| {
            let columns: Vec<String> = conn
                .prepare("SELECT name FROM pragma_table_info('index_fts') ORDER BY cid")
                .unwrap()
                .query_map([], |row| row.get(0))
                .unwrap()
                .collect::<rusqlite::Result<_>>()
                .unwrap();
            assert_eq!(
                columns,
                vec!["block_id", "doc_id", "tokens", "body"],
                "重建后的全文表按新结构：词元一列、正文原样一列"
            );
        });
        store
            .replace_doc(&rows("b", "乙", "2"), "b.wemd", FILE)
            .unwrap();
        assert_eq!(
            store
                .search_phrase(&phrase("工具 系统"), None, 50)
                .unwrap()
                .len(),
            1,
            "重建后按词元写进去的能按词搜到"
        );
    }
}
