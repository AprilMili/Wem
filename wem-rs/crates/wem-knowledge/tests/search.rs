//! 全文搜索的语义：正文和查询先切成词元，按词找，同时也按子串找一遍，两路结果
//! 取并集（按文档和块 ID 去重排序）；只有一个汉字、或者切不出词元的查询只走子串。

use std::path::Path;

use wem_knowledge::index::SearchHit;
use wem_knowledge::wemd::{Package, parse};
use wem_knowledge::workspace::Workspace;

/// 一篇文档，每个参数是一个段落块的正文。
fn doc(id: &str, paragraphs: &[&str]) -> Package {
    let children: Vec<String> = paragraphs
        .iter()
        .enumerate()
        .map(|(i, body)| {
            format!(
                "{{\"id\":\"{id}-p{i}\",\"type\":\"paragraph\",\"content\":{}}}",
                serde_json::to_string(body).unwrap()
            )
        })
        .collect();
    let text = format!(
        "{{\"id\":\"{id}\",\"type\":\"doc\",\"title\":\"\",\"children\":[{}]}}\n",
        children.join(",")
    );
    Package::new(parse(&text).unwrap())
}

/// 把几篇文档放进一个文件夹，初始化成工作空间，扫描建好索引。
fn indexed(root: &Path, docs: &[(&str, &Package)]) -> Workspace {
    std::fs::create_dir_all(root).unwrap();
    for (name, package) in docs {
        package.save(&root.join(format!("{name}.wemd"))).unwrap();
    }
    let workspace = Workspace::init(root).unwrap();
    workspace.scan().unwrap();
    workspace
}

/// 一篇文档：一个段落和一个代码块
fn doc_with_code(id: &str, paragraph: &str, code: &str, language: &str) -> Package {
    let text = format!(
        "{{\"id\":\"{id}\",\"type\":\"doc\",\"title\":\"\",\"children\":[\n  {{\"id\":\"{id}-p0\",\"type\":\"paragraph\",\"content\":{}}},\n  {{\"id\":\"{id}-c0\",\"type\":\"code_block\",\"content\":{},\"language\":{}}}\n]}}\n",
        serde_json::to_string(paragraph).unwrap(),
        serde_json::to_string(code).unwrap(),
        serde_json::to_string(language).unwrap(),
    );
    Package::new(parse(&text).unwrap())
}

/// 搜到的块 ID，按索引交回的次序。
fn hits(workspace: &Workspace, query: &str) -> Vec<String> {
    workspace
        .index()
        .search(query, None, 50)
        .unwrap()
        .into_iter()
        .map(|hit| hit.block_id)
        .collect()
}

#[test]
fn a_chinese_word_finds_the_blocks_that_use_it() {
    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(
        root.path(),
        &[
            ("甲", &doc("甲", &["这篇笔记讲索引和搜索", "另一段讲引用"])),
            ("乙", &doc("乙", &["另一段也讲索引", "没有提别的"])),
        ],
    );
    assert_eq!(
        workspace.index().search("索引", None, 50).unwrap(),
        vec![
            SearchHit {
                block_id: "乙-p0".to_string(),
                doc_id: "乙".to_string(),
                body: "另一段也讲索引".to_string(),
            },
            SearchHit {
                block_id: "甲-p0".to_string(),
                doc_id: "甲".to_string(),
                body: "这篇笔记讲索引和搜索".to_string(),
            },
        ],
        "词命中那些块，交回正文；按文档和块的 ID 排"
    );
    assert_eq!(hits(&workspace, "搜索"), vec!["甲-p0"]);
    assert_eq!(hits(&workspace, "引用"), vec!["甲-p1"]);
    assert_eq!(hits(&workspace, "没有"), vec!["乙-p1"]);
    assert!(hits(&workspace, "数据库").is_empty());
}

/// 相邻的几个词要挨在一起才算命中；各自出现但不挨着不算
#[test]
fn a_phrase_finds_only_adjacent_words() {
    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(
        root.path(),
        &[("甲", &doc("甲", &["工具系统", "工具的系统和别的内容"]))],
    );
    assert_eq!(hits(&workspace, "工具系统"), vec!["甲-p0"]);

    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(
        root.path(),
        &[("甲", &doc("甲", &["工具的系统和别的内容"]))],
    );
    assert!(
        hits(&workspace, "工具系统").is_empty(),
        "两个词都出现但不挨着，子串里也没有连着这四个字"
    );
}

/// 切成几个词时，末词按词头匹配，前面的词要整个对上
#[test]
fn the_last_word_matches_as_a_prefix() {
    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(root.path(), &[("甲", &doc("甲", &["这是一个索引数据库"]))]);
    assert_eq!(
        hits(&workspace, "索引数据"),
        vec!["甲-p0"],
        "末词「数据」按词头命中「数据库」"
    );
    assert_eq!(hits(&workspace, "索引"), vec!["甲-p0"]);
    assert!(
        hits(&workspace, "索数据").is_empty(),
        "不是末词的「索」只能整个对上，子串里也没有连着这三个字"
    );
}

/// 只有一个汉字的查询固定走子串：嵌在词中间的字也找得到
#[test]
fn a_single_han_query_looks_inside_words() {
    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(
        root.path(),
        &[("甲", &doc("甲", &["看看索引库", "引起注意"]))],
    );
    assert_eq!(
        hits(&workspace, "引"),
        vec!["甲-p0", "甲-p1"],
        "「引」在「索引」的词中间，也在「引起」的词头"
    );
}

/// 切法对不上（单查时被拆成两个字，正文里是一个词）时词索引找不到，靠同时走的子串一路找到
#[test]
fn a_word_route_miss_is_covered_by_the_substring_route() {
    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(
        root.path(),
        &[("甲", &doc("甲", &["这种设计可拔插的模块"]))],
    );
    assert_eq!(
        hits(&workspace, "可拔"),
        vec!["甲-p0"],
        "正文里「可拔」是一个词，单独查时切成了「可」「拔」"
    );
}

/// 两路并集按文档和块 ID 去重排序后再按 limit 截：同一块两路都命中只算一条，
/// 截断发生在合并之后，不是两路各自截完再拼
#[test]
fn a_limited_search_merges_both_routes_without_duplicates_and_truncates() {
    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(
        root.path(),
        &[(
            "甲",
            &doc(
                "甲",
                &[
                    // 两路都命中：词元「可」「拔」挨着，正文里也有连着「可拔」
                    "可，拔 与 可拔",
                    // 只有词元一路命中：两个词挨着，正文里没有连着「可拔」
                    "可，拔",
                    // 只有子串一路命中：正文里「可拔」是一个词，单独查时切成了「可」「拔」
                    "可拔插的模块",
                ],
            ),
        )],
    );
    let limited = workspace.index().search("可拔", None, 2).unwrap();
    let ids: Vec<&str> = limited.iter().map(|hit| hit.block_id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["甲-p0", "甲-p1"],
        "两路并集去重排序后截前 2 条：甲-p0 两路都命中只留一条，甲-p2 被截掉"
    );
    assert_eq!(
        limited.iter().filter(|hit| hit.block_id == "甲-p0").count(),
        1,
        "同一块两路都命中只算一条"
    );
    assert_eq!(
        hits(&workspace, "可拔"),
        vec!["甲-p0", "甲-p1", "甲-p2"],
        "不截断时三块都在：甲-p1 只有词元命中，甲-p2 只有子串命中"
    );
}

/// 按词元命中的一段不能把只有子串命中的另一段挤掉：两路并集
#[test]
fn the_substring_hits_are_kept_alongside_the_word_hits() {
    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(root.path(), &[("甲", &doc("甲", &["一段话", "第一段话"]))]);
    assert_eq!(
        hits(&workspace, "一段话"),
        vec!["甲-p0", "甲-p1"],
        "「第一段话」只按子串命中，也要和按词元命中的「一段话」一起回来"
    );
}

/// 一篇按词元命中、另一篇只在正文字串里出现（切法不同）：两篇都要在结果里。
/// 只看「整轮有没有命中」决定退不退子串的话，词元命中的那一篇会让另一篇悄悄消失
#[test]
fn a_word_hit_and_a_substring_only_hit_both_come_back() {
    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(
        root.path(),
        &[
            // 正文里「可拔」连成一个词，单独查「可拔」切成「可」「拔」→ 词元查不到，只有子串命中
            ("甲", &doc("甲", &["这种设计可拔插的模块"])),
            // 「可」「拔」是挨着的两个词（逗号被切掉）：词元命中，正文里没有连着「可拔」
            ("乙", &doc("乙", &["可，拔"])),
        ],
    );
    assert_eq!(
        hits(&workspace, "可拔"),
        vec!["乙-p0", "甲-p0"],
        "词元命中的和只有子串命中的都要回来，按文档和块 ID 排"
    );
}

/// 西文和数字还是按词找、不分大小写、末词按词头匹配
#[test]
fn english_and_numbers_still_search_by_word() {
    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(
        root.path(),
        &[(
            "甲",
            &doc("甲", &["Design notes designed in 2026", "别的 Design 文档"]),
        )],
    );
    assert_eq!(
        hits(&workspace, "design"),
        vec!["甲-p0", "甲-p1"],
        "不分大小写，词头命中 designed"
    );
    assert_eq!(hits(&workspace, "DESIGN"), vec!["甲-p0", "甲-p1"]);
    assert_eq!(hits(&workspace, "design notes"), vec!["甲-p0"]);
    assert_eq!(hits(&workspace, "2026"), vec!["甲-p0"]);
    assert_eq!(hits(&workspace, "202"), vec!["甲-p0"], "数字末词按词头匹配");
    assert!(hits(&workspace, "designs").is_empty());
}

/// 用户敲的每个字都是字面量：全文索引的语法字符不能把查询弄坏
#[test]
fn full_text_syntax_in_a_query_is_taken_literally() {
    let root = tempfile::tempdir().unwrap();
    let workspace = indexed(
        root.path(),
        &[("甲", &doc("甲", &["工具系统的 design 笔记 1"]))],
    );
    for query in [
        "\"",
        "\"\"",
        "*",
        "***",
        "(",
        ")",
        "-",
        "^",
        ":",
        "AND",
        "OR",
        "NOT",
        "NEAR/2",
        "工具\" OR \"x",
        "a\"b",
        "design OR 笔记",
        "  \"  ",
    ] {
        let found = workspace
            .index()
            .search(query, None, 50)
            .unwrap_or_else(|error| panic!("搜「{query}」不该出错: {error}"));
        assert!(
            found.is_empty(),
            "「{query}」不是正文里的一段，不该命中: {found:?}"
        );
    }
}

/// 代码块正文进全文索引：英文标识符和中文注释都搜得到，交回的是代码块原文
#[test]
fn code_block_bodies_are_searchable() {
    let root = tempfile::tempdir().unwrap();
    let code = "fn resolve_roots() {\n    // 索引重建之后清掉旧行\n}";
    let workspace = indexed(
        root.path(),
        &[("甲", &doc_with_code("甲", "说明", code, "rust"))],
    );
    assert_eq!(
        hits(&workspace, "resolve_roots"),
        vec!["甲-c0"],
        "英文标识符命中的是代码块"
    );
    assert_eq!(
        hits(&workspace, "索引"),
        vec!["甲-c0"],
        "中文注释命中的是代码块"
    );
    assert_eq!(
        workspace.index().search("resolve_roots", None, 50).unwrap(),
        vec![SearchHit {
            block_id: "甲-c0".to_string(),
            doc_id: "甲".to_string(),
            body: code.to_string(),
        }],
        "交回的正文是代码块原文"
    );
    assert_eq!(hits(&workspace, "说明"), vec!["甲-p0"], "段落照旧搜得到");
}
