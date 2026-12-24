//! 索引行：从一个文档包算出索引库要存的行。
//!
//! 这是一个纯函数，不碰数据库：输入一个包，输出这篇文档的全部行。行类型与写库在
//! wem-db，这里只管算。
//!
//! 索引只回答「查得快」，不存任何删掉之后算不回来的东西。块的正文只在包里，
//! 这里只有定位和结构。链接从 ref 字段和行内链接里抽出来，全文条目从文本块和代码块里来。
//! 位置就是一个整数：df 是阅读顺序，一棵子树是一段连续的区间。

use std::collections::BTreeSet;

use wem_db::{BlockRow, DocRows, RefKind, RefRow, SearchRow};

use super::tokens;
use crate::transform::markdown_options;
use crate::tree::{BlockNode, BlockType, DocTree, LinkKind};
use crate::wemd::{AssetId, BodyError, Package, canonical};

// ─── 从包算出行 ──────────────────────────────────────────────────

/// 包里的树不合法时返回错误，和保存用同一个判据
pub fn of(package: &Package) -> Result<DocRows, BodyError> {
    let mut out = Rows {
        next_df: 0,
        blocks: Vec::new(),
        refs: Vec::new(),
        search: Vec::new(),
    };
    for child in &package.doc.children {
        walk(child, None, 0, &mut out);
    }
    Ok(DocRows {
        doc_id: package.doc.id.clone(),
        title: package.doc.title.clone(),
        content_hash: content_hash(&package.doc)?,
        blocks: out.blocks,
        refs: out.refs,
        search: out.search,
    })
}

/// 正文规范形式的哈希，也就是文档的版本号。只用它的时候不必把整篇的索引行都算出来。
pub fn content_hash(tree: &DocTree) -> Result<String, BodyError> {
    // 版本号和资源 ID 是同一种内容哈希：SHA-256 的前 128 位，写成 32 个小写十六进制字符
    Ok(AssetId::of(canonical(tree)?.as_bytes()).hex())
}

/// 一棵树里全部块 ID。收集前的冲突预检用它：只看 ID，不切词、不抽链接、不算哈希。
/// 预检只看块 ID；树规则由编辑层的 check 查
pub fn block_ids(tree: &DocTree) -> Vec<&str> {
    tree.blocks().map(|node| node.id.as_str()).collect()
}

struct Rows {
    next_df: u32,
    blocks: Vec<BlockRow>,
    refs: Vec<RefRow>,
    search: Vec<SearchRow>,
}

fn walk(node: &BlockNode, parent_id: Option<&str>, depth: u16, out: &mut Rows) {
    let block_type = BlockType::from_tag(&node.block_type);
    out.blocks.push(BlockRow {
        block_id: node.id.clone(),
        parent_id: parent_id.map(str::to_string),
        df: out.next_df,
        depth,
        block_type: node.block_type.clone(),
        props: serde_json::Value::Object(node.props.clone()).to_string(),
    });
    out.next_df += 1;

    // 一个块提到的引用：ref 字段说的那一条，加上正文行内链接里的。同一个块里引用同一个
    // 目标只记一条，不管它在正文里出现几次
    let mut found: BTreeSet<(RefKind, String)> = BTreeSet::new();
    found.extend(reference_of(node, block_type));
    let body = node.content.as_deref().unwrap_or("");
    if block_type.is_some_and(BlockType::is_searchable) {
        out.search.push(SearchRow {
            block_id: node.id.clone(),
            tokens: tokens::joined(body),
            body: body.to_string(),
        });
    }
    // 代码块的正文进全文索引，但不抽行内链接：里面看着像链接的是源码
    if block_type.is_some_and(BlockType::is_text) {
        found.extend(links(body));
    }
    out.refs
        .extend(found.into_iter().map(|(kind, target)| RefRow {
            target,
            kind,
            from: node.id.clone(),
        }));

    for child in &node.children {
        walk(child, Some(&node.id), depth + 1, out);
    }
}

/// ref 字段指的是什么，由块类型决定。指向外部地址的不进索引。
fn reference_of(node: &BlockNode, block_type: Option<BlockType>) -> Option<(RefKind, String)> {
    let target = node.reference.as_deref()?;
    Some(match block_type? {
        BlockType::Image | BlockType::Audio | BlockType::Video | BlockType::File => {
            (RefKind::Asset, target.to_string())
        }
        BlockType::DocumentRef => (RefKind::Doc, target.to_string()),
        BlockType::Embed => match LinkKind::parse(target) {
            Some((kind, id)) => (ref_kind(kind), id.to_string()),
            // 不带协议的当作块 ID
            None if !target.contains("://") => (RefKind::Block, target.to_string()),
            None => return None,
        },
        // iframe 指向外部网页，不进索引
        _ => return None,
    })
}

/// 索引里记的引用种类：一条 wem 地址指向什么。
fn ref_kind(kind: LinkKind) -> RefKind {
    match kind {
        LinkKind::Doc => RefKind::Doc,
        LinkKind::Block => RefKind::Block,
        LinkKind::Asset => RefKind::Asset,
    }
}

/// 从一段行内 Markdown 里取出链接和图片的目标。
fn links(body: &str) -> impl Iterator<Item = (RefKind, String)> + '_ {
    pulldown_cmark::Parser::new_ext(body, markdown_options()).filter_map(|event| match event {
        pulldown_cmark::Event::Start(pulldown_cmark::Tag::Link { dest_url, .. })
        | pulldown_cmark::Event::Start(pulldown_cmark::Tag::Image { dest_url, .. }) => {
            LinkKind::parse(&dest_url).map(|(kind, id)| (ref_kind(kind), id.to_string()))
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wemd::{Asset, AssetId, parse};

    /// 标题、带链接的段落、代码块、两项的列表、图片、文档引用，和一个展示块
    fn package() -> Package {
        let asset = AssetId::of(b"picture");
        let text = format!(
            r#"{{"id":"d1","type":"doc","title":"索引样例","children":[
  {{"id":"h1","type":"heading","content":"标题","level":1}},
  {{"id":"p1","type":"paragraph","content":"见 [存储篇](wem://doc/d2) 和 [这一段](wem://block/h1)，图见 ![示意图](wem://asset/{asset})，还有 [外链](https://example.com)。"}},
  {{"id":"c1","type":"code_block","content":"[假的链接](wem://doc/nope)"}},
  {{"id":"l1","type":"list","ordered":false,"children":[
    {{"id":"i1","type":"list_item","content":"第一项"}},
    {{"id":"i2","type":"list_item","content":"第二项"}}
  ]}},
  {{"id":"a1","type":"image","ref":"{asset}"}},
  {{"id":"r1","type":"document_ref","ref":"d9"}},
  {{"id":"x1","type":"render","content":"{{}}"}}
]}}
"#,
            asset = asset.hex()
        );
        let mut package = Package::new(parse(&text).unwrap());
        package
            .assets
            .insert(asset, Asset::new(b"picture".to_vec(), None));
        package
    }

    #[test]
    fn blocks_are_numbered_in_reading_order_with_their_place_in_the_tree() {
        let rows = of(&package()).unwrap();
        let places: Vec<(&str, Option<&str>, u32, u16)> = rows
            .blocks
            .iter()
            .map(|row| {
                (
                    row.block_id.as_str(),
                    row.parent_id.as_deref(),
                    row.df,
                    row.depth,
                )
            })
            .collect();
        assert_eq!(
            places,
            vec![
                ("h1", None, 0, 0),
                ("p1", None, 1, 0),
                ("c1", None, 2, 0),
                ("l1", None, 3, 0),
                ("i1", Some("l1"), 4, 1),
                ("i2", Some("l1"), 5, 1),
                ("a1", None, 6, 0),
                ("r1", None, 7, 0),
                ("x1", None, 8, 0),
            ]
        );
        let heading = &rows.blocks[0];
        assert_eq!(heading.block_type, "heading");
        assert_eq!(heading.props, r#"{"level":1}"#);
        assert_eq!(rows.doc_id, "d1");
        assert_eq!(rows.title, "索引样例");
    }

    #[test]
    fn references_come_from_the_ref_field_and_from_inline_links() {
        let asset = AssetId::of(b"picture").hex();
        let rows = of(&package()).unwrap();
        let refs: BTreeSet<(&str, &str, &str)> = rows
            .refs
            .iter()
            .map(|row| (row.kind.as_str(), row.target.as_str(), row.from.as_str()))
            .collect();
        assert_eq!(
            refs,
            BTreeSet::from([
                ("doc", "d2", "p1"),
                ("block", "h1", "p1"),
                ("asset", asset.as_str(), "p1"),
                ("asset", asset.as_str(), "a1"),
                ("doc", "d9", "r1"),
            ]),
            "外链不进索引，代码块里的链接也不进"
        );
    }

    #[test]
    fn full_text_entries_hold_text_blocks_and_code_blocks() {
        let rows = of(&package()).unwrap();
        let ids: Vec<&str> = rows
            .search
            .iter()
            .map(|row| row.block_id.as_str())
            .collect();
        assert_eq!(ids, vec!["h1", "p1", "c1", "i1", "i2"]);
        assert_eq!(rows.search[0].body, "标题");
        assert_eq!(rows.search[0].tokens, "标题", "正文先切成词元，词元进索引");
        assert_eq!(
            rows.search[2].body, "[假的链接](wem://doc/nope)",
            "代码块的正文整个进全文条目，只是不抽链接"
        );
        assert!(
            !rows.search[2].tokens.is_empty(),
            "源代码也切成词元，标识符和注释才搜得到"
        );
    }

    /// 一个块里提到同一个目标几次都只记一条：反链里一个块就是一条引用方
    #[test]
    fn a_target_mentioned_twice_by_one_block_is_one_row() {
        let tree = parse(
            r#"{"id":"d1","type":"doc","title":"","children":[
  {"id":"p1","type":"paragraph","content":"先看 [存储篇](wem://doc/d2)，还是 [存储篇](wem://doc/d2)，再看 [别篇](wem://doc/d3)"},
  {"id":"e1","type":"embed","ref":"p1"}
]}"#,
        )
        .unwrap();
        let rows = of(&Package::new(tree)).unwrap();
        let refs: Vec<(&str, &str, &str)> = rows
            .refs
            .iter()
            .map(|row| (row.from.as_str(), row.kind.as_str(), row.target.as_str()))
            .collect();
        assert_eq!(
            refs,
            vec![
                ("p1", "doc", "d2"),
                ("p1", "doc", "d3"),
                ("e1", "block", "p1")
            ]
        );
    }

    #[test]
    fn the_hash_follows_the_canonical_text() {
        let mut package = package();
        let before = of(&package).unwrap().content_hash;
        assert_eq!(before.len(), 32);
        assert!(before.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(content_hash(&package.doc).unwrap(), before);
        package.doc.children[0].content = Some("改过的标题".to_string());
        assert_ne!(of(&package).unwrap().content_hash, before);
    }

    #[test]
    fn a_broken_tree_is_not_indexed() {
        let mut package = package();
        let again = package.doc.children[0].clone();
        package.doc.children.push(again);
        assert!(of(&package).is_err());
    }
}
