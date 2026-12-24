use std::path::Path;

use wem_knowledge::editing::{BlockChange, OpError, Position, insert, insert_many, update};
use wem_knowledge::index::{BlockConflict, BlockRef};
use wem_knowledge::standalone::{self, StandaloneError};
use wem_knowledge::tree::BlockNode;
use wem_knowledge::wemd::{AssetId, Package, parse};
use wem_knowledge::workspace::{Scan, Workspace, WorkspaceError};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";

/// 一篇只有一个段落的文档。body 的长度会变，文件大小跟着变。
fn package(id: &str, title: &str, body: &str) -> Package {
    let text = format!(
        "{{\"id\":\"{id}\",\"type\":\"doc\",\"title\":\"{title}\",\"children\":[\n  {{\"id\":\"{id}-p\",\"type\":\"paragraph\",\"content\":\"{body}\"}}\n]}}\n"
    );
    Package::new(parse(&text).unwrap())
}

/// 一个初始化好的空工作空间，和真实使用时一样：索引在它自己的 .wem 里。
fn workspace(root: &Path) -> Workspace {
    Workspace::init(root).unwrap()
}

fn save(root: &Path, relative: &str, package: &Package) {
    let path = root.join(relative);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    package.save(&path).unwrap();
}

fn paths(workspace: &Workspace) -> Vec<String> {
    let mut found: Vec<String> = workspace
        .index()
        .docs()
        .unwrap()
        .into_iter()
        .map(|doc| doc.path)
        .collect();
    found.sort();
    found
}

#[test]
fn new_files_are_indexed_and_gone_files_are_dropped() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一篇"));
    save(root.path(), "笔记/乙.wemd", &package("d-b", "乙", "第二篇"));

    let workspace = workspace(root.path());
    let mut indexed = workspace.scan().unwrap().indexed;
    indexed.sort();
    assert_eq!(indexed, vec!["d-a", "d-b"]);
    assert_eq!(paths(&workspace), vec!["甲.wemd", "笔记/乙.wemd"]);
    let titles: Vec<String> = workspace
        .index()
        .docs()
        .unwrap()
        .into_iter()
        .map(|doc| doc.title)
        .collect();
    assert_eq!(titles.len(), 2);

    std::fs::remove_file(root.path().join("甲.wemd")).unwrap();
    let again = workspace.scan().unwrap();
    assert_eq!(again.removed, vec!["d-a"]);
    assert_eq!(again.unchanged, 1);
    assert_eq!(paths(&workspace), vec!["笔记/乙.wemd"]);
    assert_eq!(workspace.index().doc_of_block("d-a-p").unwrap(), None);
}

#[test]
fn unchanged_files_are_not_opened() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一篇"));
    save(root.path(), "乙.wemd", &package("d-b", "乙", "第二篇"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();
    let again = workspace.scan().unwrap();
    assert_eq!(
        again,
        Scan {
            unchanged: 2,
            ..Scan::default()
        }
    );
}

#[test]
fn a_changed_file_is_reindexed() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "短"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();
    assert!(
        workspace
            .index()
            .search("长了很多的那一段", None, 50)
            .unwrap()
            .is_empty()
    );

    save(
        root.path(),
        "甲.wemd",
        &package("d-a", "甲", "长了很多的那一段"),
    );
    let again = workspace.scan().unwrap();
    assert_eq!(again.indexed, vec!["d-a"]);
    let hits = workspace
        .index()
        .search("长了很多的那一段", None, 50)
        .unwrap();
    assert_eq!(hits.len(), 1);
}

#[test]
fn a_renamed_file_is_relocated_not_reindexed() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一篇"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    std::fs::create_dir_all(root.path().join("归档")).unwrap();
    std::fs::rename(
        root.path().join("甲.wemd"),
        root.path().join("归档/丙.wemd"),
    )
    .unwrap();
    let again = workspace.scan().unwrap();
    assert_eq!(again.relocated, vec!["d-a"]);
    assert!(again.indexed.is_empty(), "改名不该重建索引");
    assert_eq!(workspace.index().doc_by_path("甲.wemd").unwrap(), None);
    assert_eq!(
        workspace
            .index()
            .doc_by_path("归档/丙.wemd")
            .unwrap()
            .unwrap()
            .title,
        "甲"
    );
}

#[test]
fn dot_files_are_skipped() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一篇"));
    save(
        root.path(),
        "笔记/乙.wemd",
        &package("d-b", "乙", "别的文件夹照常扫"),
    );
    save(
        root.path(),
        ".甲.wemd.tmp",
        &package("d-c", "丙", "临时文件"),
    );
    save(
        root.path(),
        "笔记/.丁.wemd",
        &package("d-d", "丁", "隐藏文件"),
    );
    std::fs::write(root.path().join("说明.txt"), "不是文档包").unwrap();

    let workspace = workspace(root.path());
    workspace.scan().unwrap();
    assert_eq!(paths(&workspace), vec!["甲.wemd", "笔记/乙.wemd"]);
}

/// 工作空间套工作空间：里面的文件夹自己成为一个工作空间之后，它的文档只属于里面那个
#[test]
fn a_nested_workspace_keeps_its_own_documents() {
    let outer = tempfile::tempdir().unwrap();
    save(
        outer.path(),
        "外面的.wemd",
        &package("d-a", "外面", "外层的文档"),
    );
    save(
        outer.path(),
        "里面/里面的.wemd",
        &package("d-b", "里面", "里层的文档"),
    );

    // 里面的文件夹还只是一个普通的子文件夹，外层照常扫到它的文档
    let workspace = workspace(outer.path());
    workspace.scan().unwrap();
    assert_eq!(paths(&workspace), vec!["外面的.wemd", "里面/里面的.wemd"]);

    // 把里面打开成工作空间之后，外层不再把它的文档当成自己的
    Workspace::init(&outer.path().join("里面")).unwrap();
    let scan = workspace.scan().unwrap();
    assert_eq!(paths(&workspace), vec!["外面的.wemd"]);
    assert_eq!(scan.removed, vec!["d-b"], "外层索引里它的行让位");
}

/// 初始化一个工作空间：文件夹里只多出一个 .wem，原来有什么都不动
#[test]
fn initializing_a_folder_makes_it_a_workspace() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一篇"));
    std::fs::write(root.path().join("说明.txt"), "原来的文件").unwrap();

    let workspace = Workspace::init(root.path()).unwrap();
    let mut top: Vec<String> = std::fs::read_dir(workspace.root())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    top.sort();
    assert_eq!(top, vec![".wem", "甲.wemd", "说明.txt"], "只多出一个 .wem");

    let meta = workspace.root().join(".wem");
    assert_eq!(
        std::fs::read_to_string(meta.join(".gitignore")).unwrap(),
        "*\n",
        "自带一条星号的忽略规则，整个目录不进 git 的状态"
    );
    assert!(meta.join("index.sqlite").is_file(), "索引库在 .wem 里");
    assert!(
        workspace.index().docs().unwrap().is_empty(),
        "打开不扫描，索引要扫一遍才有"
    );

    workspace.scan().unwrap();
    assert_eq!(workspace.index().docs().unwrap().len(), 1);

    // 再打开一次还是这个工作空间，索引还在，不用重扫
    let again = Workspace::init(root.path()).unwrap();
    assert_eq!(again.root(), workspace.root());
    assert_eq!(again.index().docs().unwrap().len(), 1);
}

#[test]
fn deleting_the_meta_dir_turns_a_workspace_back_into_a_folder() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一篇"));
    Workspace::init(root.path()).unwrap().scan().unwrap();

    std::fs::remove_dir_all(root.path().join(".wem")).unwrap();
    assert!(root.path().join("甲.wemd").is_file(), "文档一个不少");
    // 没有 .wem 就只是一个文件夹：打开它会被拒，不会顺手替它初始化
    assert!(matches!(
        Workspace::open(root.path()),
        Err(WorkspaceError::NotInitialized { .. })
    ));
    assert!(!root.path().join(".wem").exists(), "打开不写任何东西");
    // 重新初始化：索引从文档重建
    let workspace = Workspace::init(root.path()).unwrap();
    assert!(workspace.index().docs().unwrap().is_empty(), "索引是新的");
    workspace.scan().unwrap();
    assert_eq!(workspace.index().docs().unwrap().len(), 1, "扫一遍就回来");
}

/// 打开一个从没初始化过的文件夹会被拒，而且不往文件夹里写东西
#[test]
fn opening_a_folder_that_was_never_initialized_is_refused() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一篇"));
    assert!(matches!(
        Workspace::open(root.path()),
        Err(WorkspaceError::NotInitialized { .. })
    ));
    assert!(!root.path().join(".wem").exists(), "打开不写任何东西");
}

#[test]
fn only_an_existing_folder_can_be_opened() {
    let root = tempfile::tempdir().unwrap();
    assert!(
        matches!(
            Workspace::open(&root.path().join("没有这个文件夹")),
            Err(WorkspaceError::OpenRoot { .. })
        ),
        "文件夹不在就打不开"
    );
    let file = root.path().join("a.txt");
    std::fs::write(&file, "").unwrap();
    assert!(
        matches!(
            Workspace::open(&file),
            Err(WorkspaceError::NotAFolder { .. })
        ),
        "文件不是工作空间"
    );
}

#[test]
fn a_broken_file_is_reported_and_the_others_are_still_indexed() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一篇"));
    std::fs::write(root.path().join("坏.wemd"), "这不是一个包").unwrap();
    save(root.path(), "笔记/乙.wemd", &package("d-b", "乙", "第二篇"));

    let workspace = workspace(root.path());
    let scan = workspace.scan().unwrap();
    let mut indexed = scan.indexed;
    indexed.sort();
    assert_eq!(indexed, vec!["d-a", "d-b"], "坏包不挡别的文档进索引");
    assert_eq!(paths(&workspace), vec!["甲.wemd", "笔记/乙.wemd"]);
    assert_eq!(scan.broken.len(), 1, "报的是打不开的那个包");
    assert_eq!(scan.broken[0].path, "坏.wemd");
    assert!(
        scan.broken[0].error.contains("坏.wemd"),
        "应说明是哪个文件打不开: {}",
        scan.broken[0].error
    );
}

/// 登记在案的文件读不出来：可能是别的工具正在写，索引里它原来的行留着不动
#[test]
fn a_registered_document_that_cannot_be_read_keeps_its_rows() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一篇"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    std::fs::write(root.path().join("甲.wemd"), "写了一半").unwrap();
    let scan = workspace.scan().unwrap();
    assert_eq!(scan.broken.len(), 1);
    assert!(scan.removed.is_empty(), "不能因为读不出来就把它删了");
    assert_eq!(paths(&workspace), vec!["甲.wemd"]);
    assert_eq!(
        workspace.index().doc_of_block("d-a-p").unwrap().as_deref(),
        Some("d-a")
    );
}

fn paragraph(id: &str, content: &str) -> BlockNode {
    BlockNode {
        id: id.to_string(),
        block_type: "paragraph".to_string(),
        content: Some(content.to_string()),
        reference: None,
        props: serde_json::Map::new(),
        children: Vec::new(),
    }
}

/// 磁盘上这一篇现在的正文哈希，也就是一个读者读到的那一版
fn hash_on_disk(root: &Path, relative: &str) -> String {
    wem_knowledge::index::rows::of(&Package::open(&root.join(relative)).unwrap())
        .unwrap()
        .content_hash
}

#[test]
fn editing_goes_through_the_file_and_the_index() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "原来的一段"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    let edited = workspace
        .edit("d-a", None, |tree| {
            update(
                tree,
                "d-a-p",
                BlockChange {
                    content: Some(Some("改过的一段".into())),
                    ..BlockChange::default()
                },
            )
        })
        .unwrap();
    assert_eq!(
        edited.document.get("d-a-p").unwrap().content.as_deref(),
        Some("改过的一段")
    );

    // 再打开一次，拿到的就是刚改完的这一版
    assert_eq!(workspace.open_document("d-a").unwrap(), edited);
    // 索引跟着变了
    assert!(
        workspace
            .index()
            .search("原来的一段", None, 50)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        workspace
            .index()
            .search("改过的一段", None, 50)
            .unwrap()
            .len(),
        1
    );
    // 再扫一遍，什么都不用做
    assert_eq!(workspace.scan().unwrap().unchanged, 1);
}

#[test]
fn a_refused_change_leaves_the_file_and_the_index_alone() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "原来的一段"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    let error = workspace
        .edit("d-a", None, |tree| {
            update(tree, "没有这个块", BlockChange::default())
        })
        .unwrap_err();
    assert!(matches!(error, WorkspaceError::Op { .. }), "{error}");
    assert!(matches!(
        workspace.edit("没有这篇", None, |_| Ok(())).unwrap_err(),
        WorkspaceError::UnknownDoc(_)
    ));

    assert_eq!(
        Package::open(&root.path().join("甲.wemd")).unwrap(),
        package("d-a", "甲", "原来的一段")
    );
    assert_eq!(
        workspace
            .index()
            .search("原来的一段", None, 50)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(workspace.scan().unwrap().unchanged, 1);
}

#[test]
fn a_change_must_be_based_on_what_the_writer_read() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一版"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();
    let read = hash_on_disk(root.path(), "甲.wemd");

    // 带着读到的版本，改得动
    workspace
        .edit("d-a", Some(&read), |tree| {
            insert(tree, Position::default(), paragraph("n1", "新的一段"))
        })
        .unwrap();
    assert_ne!(hash_on_disk(root.path(), "甲.wemd"), read);

    // 还拿旧版本来的，拒绝，文件不动
    let error = workspace
        .edit("d-a", Some(&read), |tree| {
            insert(tree, Position::default(), paragraph("n2", "又一段"))
        })
        .unwrap_err();
    assert!(matches!(error, WorkspaceError::Stale { .. }), "{error}");
    let on_disk = Package::open(&root.path().join("甲.wemd")).unwrap();
    assert!(on_disk.doc.get("n1").is_some());
    assert!(on_disk.doc.get("n2").is_none());
}

#[test]
fn a_new_document_is_written_indexed_and_openable() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());

    let opened = workspace.create("", "第一篇").unwrap();
    assert_eq!(opened.document.title, "第一篇");
    assert!(opened.document.children.is_empty());
    assert!(!opened.version.is_empty());
    assert!(
        root.path().join("第一篇.wemd").exists(),
        "文件名用标题，文件在工作空间根上"
    );
    assert_eq!(workspace.index().docs().unwrap().len(), 1);
    assert_eq!(
        workspace.open_document(&opened.document.id).unwrap(),
        opened,
        "打开拿到的和刚建的一样，版本号也一样"
    );
}

#[test]
fn a_new_document_can_start_in_a_folder() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());

    let opened = workspace.create("资料/读书", "笔记").unwrap();
    assert!(
        root.path()
            .join("资料")
            .join("读书")
            .join("笔记.wemd")
            .exists()
    );
    assert_eq!(
        workspace.index().docs().unwrap()[0].path,
        "资料/读书/笔记.wemd"
    );
    assert_eq!(
        workspace.open_document(&opened.document.id).unwrap(),
        opened
    );
}

#[test]
fn folders_are_checked_before_anything_is_written() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    let before: Vec<String> = std::fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    let outside = [
        "..",
        "../外面",
        "/根下",
        ".隐藏",
        "./.git/x",
        "CON",
        "资料/nul",
        "资料/COM1.txt/x",
    ];
    for folder in outside {
        assert!(
            matches!(
                workspace.create(folder, "甲"),
                Err(WorkspaceError::BadFolder { .. })
            ),
            "{folder} 应被拒绝"
        );
    }
    if cfg!(windows) {
        assert!(
            matches!(
                workspace.create("C:\\外面", "甲"),
                Err(WorkspaceError::BadFolder { .. })
            ),
            "盘符开头的路径应被拒绝"
        );
    }
    assert!(workspace.index().docs().unwrap().is_empty(), "什么都没写");
    let after: Vec<String> = std::fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(after, before, "连文件夹都没建");
}

#[test]
fn creating_folders_makes_real_directories() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());

    workspace.create_folder("资料").unwrap();
    assert!(root.path().join("资料").is_dir(), "单级：真建目录");
    workspace.create_folder("资料\\读书/更深").unwrap();
    assert!(
        root.path().join("资料").join("读书").join("更深").is_dir(),
        "多级：父目录一起建，反斜杠当分隔符"
    );

    let exists = workspace.create_folder("资料/读书").unwrap_err();
    assert_eq!(exists.to_string(), "文件夹 资料/读书 已经存在");
    assert!(matches!(exists, WorkspaceError::FolderExists { .. }));

    for folder in [
        ".",
        "./x",
        "a/./b",
        "..",
        "../外面",
        "/根下",
        ".隐藏",
        "资料/.隐藏",
    ] {
        assert!(
            matches!(
                workspace.create_folder(folder),
                Err(WorkspaceError::BadFolder { .. })
            ),
            "{folder} 应被拒绝"
        );
    }
    assert!(matches!(
        workspace.create_folder(""),
        Err(WorkspaceError::FolderIsRoot)
    ));
    assert!(matches!(
        workspace.create_folder(".wem"),
        Err(WorkspaceError::BadFolder { .. })
    ));
    assert!(root.path().join(".wem").is_dir(), ".wem 还在");

    // 同名的位置上是个文件：建不出来，回参数不对而不是磁盘失败
    std::fs::write(root.path().join("占位"), "x").unwrap();
    assert!(matches!(
        workspace.create_folder("占位"),
        Err(WorkspaceError::BadFolder { .. })
    ));
    assert!(matches!(
        workspace.create_folder("占位/子"),
        Err(WorkspaceError::BadFolder { .. })
    ));
}

#[test]
fn deleting_a_folder_needs_it_empty() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());

    workspace.create_folder("空").unwrap();
    workspace.delete_folder("空").unwrap();
    assert!(!root.path().join("空").exists(), "空文件夹删掉了");

    let missing = workspace.delete_folder("没有这个").unwrap_err();
    assert!(
        matches!(missing, WorkspaceError::UnknownFolder(_)),
        "{missing}"
    );
    assert_eq!(missing.to_string(), "工作空间里没有 没有这个 这个文件夹");

    workspace.create("资料", "一").unwrap();
    workspace.create("资料", "二").unwrap();
    workspace.create("资料", "三").unwrap();
    workspace.create_folder("资料/子").unwrap();
    let not_empty = workspace.delete_folder("资料").unwrap_err();
    assert!(matches!(not_empty, WorkspaceError::FolderNotEmpty { .. }));
    assert_eq!(
        not_empty.to_string(),
        "文件夹 资料 里有 3 篇文档、1 个子文件夹，只能删空文件夹"
    );
    assert!(root.path().join("资料").is_dir(), "非空文件夹没删");

    workspace.create_folder("隐藏").unwrap();
    std::fs::write(root.path().join("隐藏").join(".keep"), "x").unwrap();
    let hidden = workspace.delete_folder("隐藏").unwrap_err();
    assert_eq!(
        hidden.to_string(),
        "文件夹 隐藏 里有 1 个文件，只能删空文件夹",
        "点开头的文件也算内容"
    );

    assert!(matches!(
        workspace.delete_folder(""),
        Err(WorkspaceError::FolderIsRoot)
    ));
    assert!(matches!(
        workspace.delete_folder("."),
        Err(WorkspaceError::BadFolder { .. })
    ));
    assert!(matches!(
        workspace.delete_folder(".wem"),
        Err(WorkspaceError::BadFolder { .. })
    ));
    assert!(root.path().join(".wem").is_dir(), ".wem 留着");
}

#[test]
fn listing_folders_includes_empty_directories_and_skips_hidden_ones() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());

    workspace.create("资料", "甲").unwrap();
    workspace.create_folder("资料/空的").unwrap();
    workspace.create_folder("资料/读书/更深").unwrap();
    workspace.create_folder("封面").unwrap();
    std::fs::create_dir_all(root.path().join(".隐藏").join("里面")).unwrap();
    std::fs::create_dir_all(root.path().join("资料").join(".藏")).unwrap();

    let found = workspace.folders().unwrap();
    assert_eq!(
        found,
        vec!["封面", "资料", "资料/空的", "资料/读书", "资料/读书/更深"],
        "含空目录、按路径排；点开头的目录和 .wem 不列"
    );
    assert!(
        found.iter().all(|path| !path.contains('\\')),
        "路径口径和文档一样用正斜杠: {found:?}"
    );
}

#[test]
fn renaming_a_document_renames_its_file_and_keeps_its_id() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "正文"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    let opened = workspace.rename("d-a", None, "乙", None).unwrap();
    assert_eq!(opened.document.title, "乙");
    assert_eq!(opened.document.id, "d-a", "ID 不变，引用它的链接不会断");
    assert!(root.path().join("乙.wemd").exists());
    assert!(!root.path().join("甲.wemd").exists(), "旧文件不在了");
    assert_eq!(workspace.index().docs().unwrap()[0].path, "乙.wemd");
    assert_eq!(workspace.open_document("d-a").unwrap(), opened);
    assert_eq!(
        workspace.scan().unwrap().unchanged,
        1,
        "扫描认得这就是原来那一篇"
    );

    let same = workspace
        .rename("d-a", Some(&opened.version), "乙", None)
        .unwrap();
    assert_eq!(same, opened, "标题没变，什么都没动");
}

/// 换文件夹：文件按标题落到目标文件夹，索引路径跟着改，扫描认得没变
#[test]
fn moving_a_document_into_an_existing_folder_keeps_its_content_and_index() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    workspace.create_folder("资料/读书").unwrap();
    let created = workspace.create("归档", "甲").unwrap();
    let doc_id = created.document.id.clone();

    let moved = workspace
        .rename(&doc_id, Some(&created.version), "甲", Some("资料/读书"))
        .unwrap();
    assert_eq!(moved, created, "标题和正文都没动，版本号不变");
    assert!(root.path().join("资料/读书/甲.wemd").is_file());
    assert!(!root.path().join("归档/甲.wemd").exists(), "旧文件挪走了");
    assert_eq!(
        workspace.index().doc_by_id(&doc_id).unwrap().unwrap().path,
        "资料/读书/甲.wemd"
    );
    assert_eq!(workspace.open_document(&doc_id).unwrap(), moved);
    assert_eq!(
        workspace.scan().unwrap(),
        Scan {
            unchanged: 1,
            ..Scan::default()
        },
        "索引已经跟上，扫描无事可做"
    );

    // 空串是根
    let home = workspace.rename(&doc_id, None, "甲", Some("")).unwrap();
    assert_eq!(home, created);
    assert!(root.path().join("甲.wemd").is_file());
    assert!(!root.path().join("资料/读书/甲.wemd").exists());
    assert_eq!(
        workspace.index().doc_by_id(&doc_id).unwrap().unwrap().path,
        "甲.wemd"
    );
    assert_eq!(
        workspace.scan().unwrap(),
        Scan {
            unchanged: 1,
            ..Scan::default()
        }
    );
}

/// 换文件夹被拒的几种：目标文件夹不存在、路径不合法、目标里已经有同名的另一篇。
/// 被拒时源文件一个字节不动，不替用户建文件夹，也不自动加 (2)
#[test]
fn moving_refuses_missing_folders_taken_names_and_bad_paths_without_touching_the_file() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "资料/甲.wemd", &package("d-a", "甲", "这一篇"));
    save(root.path(), "归档/甲.wemd", &package("d-b", "甲", "先来的"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();
    let before = std::fs::read(root.path().join("资料/甲.wemd")).unwrap();

    let missing = workspace
        .rename("d-a", None, "甲", Some("没有这个文件夹"))
        .unwrap_err();
    assert!(
        matches!(missing, WorkspaceError::UnknownFolder(_)),
        "{missing}"
    );
    assert!(
        !root.path().join("没有这个文件夹").exists(),
        "不替用户建文件夹"
    );

    for bad in ["..", "资料/./读书", ".隐藏", "资料/../归档"] {
        let error = workspace.rename("d-a", None, "甲", Some(bad)).unwrap_err();
        assert!(
            matches!(error, WorkspaceError::BadFolder { .. }),
            "{bad}: {error}"
        );
    }

    let taken = workspace
        .rename("d-a", None, "甲", Some("归档"))
        .unwrap_err();
    assert!(matches!(taken, WorkspaceError::NameTaken { .. }), "{taken}");
    assert_eq!(taken.to_string(), "文件夹 归档 里已经有同名的文档了");
    assert!(
        !root.path().join("归档/甲 (2).wemd").exists(),
        "不自动加 (2)"
    );
    assert_eq!(
        Package::open(&root.path().join("归档/甲.wemd"))
            .unwrap()
            .doc
            .id,
        "d-b",
        "先来的那篇没被盖掉"
    );
    assert_eq!(
        std::fs::read(root.path().join("资料/甲.wemd")).unwrap(),
        before,
        "被拒的移动没碰源文件"
    );
    assert_eq!(paths(&workspace), vec!["归档/甲.wemd", "资料/甲.wemd"]);
    assert_eq!(
        workspace.scan().unwrap(),
        Scan {
            unchanged: 2,
            ..Scan::default()
        }
    );

    // 根也算目标文件夹：根上已经有同名文档一样拒
    save(root.path(), "甲.wemd", &package("d-c", "甲", "根上那篇"));
    workspace.scan().unwrap();
    let root_taken = workspace.rename("d-a", None, "甲", Some("")).unwrap_err();
    assert!(
        matches!(root_taken, WorkspaceError::NameTaken { .. }),
        "{root_taken}"
    );
    assert_eq!(root_taken.to_string(), "根目录里已经有同名的文档了");
    assert!(root.path().join("资料/甲.wemd").is_file());
}

/// 标题和文件夹一起改：新标题落到目标文件夹，旧路径删掉，索引和扫描都跟上
#[test]
fn renaming_and_moving_at_once_lands_the_new_name_under_the_target() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    workspace.create_folder("资料/读书").unwrap();
    let created = workspace.create("", "甲").unwrap();
    let doc_id = created.document.id.clone();

    let moved = workspace
        .rename(&doc_id, Some(&created.version), "乙", Some("资料/读书"))
        .unwrap();
    assert_eq!(moved.document.title, "乙");
    assert_eq!(moved.document.id, doc_id);
    assert!(root.path().join("资料/读书/乙.wemd").is_file());
    assert!(!root.path().join("甲.wemd").exists(), "旧文件删掉了");
    assert_eq!(
        workspace.index().doc_by_id(&doc_id).unwrap().unwrap().path,
        "资料/读书/乙.wemd"
    );
    assert_eq!(workspace.open_document(&doc_id).unwrap(), moved);
    assert_eq!(
        workspace.scan().unwrap(),
        Scan {
            unchanged: 1,
            ..Scan::default()
        }
    );

    // 新标题在目标文件夹里也撞名：一样拒绝，源文件不动
    workspace.create_folder("归档").unwrap();
    workspace.create("归档", "乙").unwrap();
    let taken = workspace
        .rename(&doc_id, None, "乙", Some("归档"))
        .unwrap_err();
    assert!(matches!(taken, WorkspaceError::NameTaken { .. }), "{taken}");
    assert!(root.path().join("资料/读书/乙.wemd").is_file());
}

/// 版本旧了：换文件夹也按同一道版本核对拒绝，文件还在原处
#[test]
fn a_stale_version_refuses_a_move_and_leaves_the_file_alone() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "资料/甲.wemd", &package("d-a", "甲", "这一段"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    let error = workspace
        .rename("d-a", Some("不是这一版的哈希"), "甲", Some(""))
        .unwrap_err();
    assert!(matches!(error, WorkspaceError::Stale { .. }), "{error}");
    assert!(root.path().join("资料/甲.wemd").is_file());
    assert!(!root.path().join("甲.wemd").exists());
    assert_eq!(paths(&workspace), vec!["资料/甲.wemd"]);
}

#[test]
fn a_new_document_with_a_taken_title_gets_a_number() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    workspace.create("", "甲").unwrap();
    workspace.create("", "甲").unwrap();

    let paths: Vec<String> = workspace
        .index()
        .docs()
        .unwrap()
        .into_iter()
        .map(|doc| doc.path)
        .collect();
    assert_eq!(
        paths,
        vec!["甲 (2).wemd".to_string(), "甲.wemd".to_string()]
    );
}

#[test]
fn dropping_the_index_and_rescanning_gives_the_same_rows() {
    let root = tempfile::tempdir().unwrap();
    save(
        root.path(),
        "甲.wemd",
        &package("d-a", "甲", "工具系统的笔记"),
    );
    save(
        root.path(),
        "资料/乙.wemd",
        &package("d-b", "乙", "别的内容"),
    );
    let workspace = workspace(root.path());
    workspace.scan().unwrap();
    let before = workspace.index().docs().unwrap();
    let hits_before = workspace.index().search("工具", None, 50).unwrap();

    // 删掉索引库文件再打开：索引是从文档算出来的，打开后是空的
    drop(workspace);
    std::fs::remove_file(root.path().join(".wem").join("index.sqlite")).unwrap();
    let workspace = Workspace::open(root.path()).unwrap();
    assert!(workspace.index().docs().unwrap().is_empty(), "索引已经清空");

    workspace.scan().unwrap();
    assert_eq!(
        workspace.index().docs().unwrap(),
        before,
        "删掉索引重建之后，行和重建前一致"
    );
    assert_eq!(
        workspace.index().search("工具", None, 50).unwrap(),
        hits_before
    );
}

#[test]
fn a_copied_file_is_reported_not_adopted() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "正文"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();
    // 手工复制了一份：两个文件里是同一篇文档
    std::fs::copy(
        root.path().join("甲.wemd"),
        root.path().join("甲 - 副本.wemd"),
    )
    .unwrap();

    for _ in 0..2 {
        let scan = workspace.scan().unwrap();
        assert_eq!(scan.duplicates, vec!["甲 - 副本.wemd".to_string()]);
        assert!(scan.relocated.is_empty(), "不能把它当成改名");
        let left = workspace.index().docs().unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].path, "甲.wemd", "认的还是登记在案的那一个");
    }
}

/// 改名时旧文件没删掉，或者有人复制了一份又改了副本：同一篇文档的两个文件正文不一样，
/// 也还是认登记在案的那个，不然每扫一遍索引都在两个文件之间来回改
#[test]
fn a_stale_copy_with_a_different_body_is_still_a_copy() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "正文"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    let mut copy = Package::open(&root.path().join("甲.wemd")).unwrap();
    copy.doc.title = "乙".to_string();
    save(root.path(), "乙.wemd", &copy);

    for _ in 0..2 {
        let scan = workspace.scan().unwrap();
        assert_eq!(scan.duplicates, vec!["乙.wemd".to_string()]);
        assert!(scan.indexed.is_empty() && scan.relocated.is_empty());
        let docs = workspace.index().docs().unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(
            (docs[0].path.as_str(), docs[0].title.as_str()),
            ("甲.wemd", "甲")
        );
    }
}

/// 一个文件被另一个文档盖掉了（在资源管理器里改名盖到另一篇上）：被盖的那一篇从索引里
/// 消失，盖过去的那一篇只是换了路径。扫描不能因为一条路径上原来住着别的文档就整遍失败
#[test]
fn a_file_renamed_over_another_document_leaves_one_document_at_that_path() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "第一篇"));
    save(
        root.path(),
        "乙.wemd",
        &package("d-b", "乙", "第二篇，长一些"),
    );
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    // 甲.wemd 改名盖在乙.wemd 上：甲走了，乙被盖掉了
    std::fs::rename(root.path().join("甲.wemd"), root.path().join("乙.wemd")).unwrap();

    let scan = workspace.scan().unwrap();
    assert_eq!(scan.relocated, vec!["d-a"], "甲只是换了路径");
    assert_eq!(scan.removed, vec!["d-b"], "被盖掉的那一篇从索引里消失");
    assert_eq!(paths(&workspace), vec!["乙.wemd"], "一条路径上只有一篇");
    assert_eq!(
        workspace.index().doc_by_id("d-a").unwrap().unwrap().path,
        "乙.wemd"
    );
    assert_eq!(workspace.index().doc_by_id("d-b").unwrap(), None);
    assert_eq!(
        workspace.index().doc_of_block("d-b-p").unwrap(),
        None,
        "被盖掉的那一篇的块一起走"
    );
    assert_eq!(
        workspace.scan().unwrap().unchanged,
        1,
        "再扫一遍什么都不用做"
    );
}

/// Windows 上旧文件被别的程序开着删不掉，是留下这种一对文件最常见的来路
#[cfg(windows)]
#[test]
fn an_undeletable_old_file_after_a_rename_is_a_copy_not_the_document() {
    use std::os::windows::fs::OpenOptionsExt;

    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    let created = workspace.create("", "甲").unwrap();
    let doc_id = created.document.id.clone();
    // 另一个程序开着旧文件读，不许删它
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(1)
        .open(root.path().join("甲.wemd"))
        .unwrap();

    let renamed = workspace
        .rename(&doc_id, Some(&created.version), "乙", None)
        .unwrap();
    assert!(root.path().join("甲.wemd").exists(), "旧文件删不掉，还在");
    assert!(root.path().join("乙.wemd").exists());

    for _ in 0..2 {
        let scan = workspace.scan().unwrap();
        assert_eq!(scan.duplicates, vec!["甲.wemd".to_string()]);
        let docs = workspace.index().docs().unwrap();
        assert_eq!(docs.len(), 1);
        assert_eq!(
            (docs[0].path.as_str(), docs[0].title.as_str()),
            ("乙.wemd", "乙")
        );
    }
    assert_eq!(
        workspace.open_document(&doc_id).unwrap(),
        renamed,
        "打开的还是改名之后的那一版"
    );
    drop(held);
}

/// 只改大小写：在不区分大小写的文件系统上存盘覆盖的是同一个文件，删旧路径会把刚存的删掉。
/// 不比较路径字符串，区分和不区分大小写的系统上断言都成立
#[test]
fn renaming_with_a_different_case_keeps_the_document() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    let created = workspace.create("", "note").unwrap();
    let doc_id = created.document.id.clone();

    let renamed = workspace
        .rename(&doc_id, Some(&created.version), "Note", None)
        .unwrap();
    assert_eq!(renamed.document.title, "Note");
    assert_eq!(
        workspace.open_document(&doc_id).unwrap(),
        renamed,
        "只改大小写之后还打得开"
    );
    let files: Vec<_> = std::fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".wemd"))
        .collect();
    assert_eq!(
        files,
        vec!["Note.wemd"],
        "磁盘上只有一个文档包，名字是新的写法"
    );
    assert_eq!(workspace.scan().unwrap().unchanged, 1);
}

#[test]
fn a_windows_device_name_as_a_title_still_saves() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    let created = workspace.create("", "NUL.txt").unwrap();
    assert!(root.path().join("NUL_.txt.wemd").exists());
    assert_eq!(
        workspace
            .open_document(&created.document.id)
            .unwrap()
            .document
            .title,
        "NUL.txt",
        "标题原样留着，只改文件名"
    );
}

#[test]
fn a_very_long_title_gets_a_file_name_that_fits_a_path() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    let title = "长".repeat(200);

    let created = workspace.create("", &title).unwrap();
    let name = std::fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .find(|name| name.ends_with(".wemd"))
        .expect("新建的文档包在磁盘上");
    assert!(name.chars().count() <= 120 + ".wemd".len());
    assert_eq!(
        workspace
            .open_document(&created.document.id)
            .unwrap()
            .document
            .title,
        title
    );
}

#[test]
fn an_asset_can_be_put_into_and_read_from_a_document() {
    let root = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    let created = workspace.create("", "笔记").unwrap();
    let doc_id = created.document.id.clone();

    let put = workspace
        .put_asset(
            &doc_id,
            Some(&created.version),
            PNG.to_vec(),
            Some("image/png"),
        )
        .unwrap();
    assert_eq!(put.snapshot, created, "正文没动，交回的还是这一版");
    assert_eq!(put.asset_id, AssetId::of(PNG).hex());
    assert_eq!(
        Package::open(&root.path().join("笔记.wemd"))
            .unwrap()
            .assets
            .len(),
        1,
        "资源进了包"
    );

    let asset = workspace.asset(&doc_id, &put.asset_id).unwrap();
    assert_eq!(asset.bytes, PNG);
    assert_eq!(asset.mime(), "image/png");

    // 同一份内容再放一次，不重复；扫描也不用重新打开它
    let again = workspace
        .put_asset(&doc_id, None, PNG.to_vec(), None)
        .unwrap();
    assert_eq!(again.asset_id, put.asset_id);
    assert_eq!(workspace.scan().unwrap().unchanged, 1);

    assert!(matches!(
        workspace.asset(&doc_id, &"0".repeat(32)),
        Err(WorkspaceError::UnknownAsset { .. })
    ));
    assert!(matches!(
        workspace.asset(&doc_id, "不是资源 ID"),
        Err(WorkspaceError::UnknownAsset { .. })
    ));
    // 版本旧了，拒绝，包不变
    assert!(matches!(
        workspace.put_asset(&doc_id, Some("旧的版本"), b"other".to_vec(), None),
        Err(WorkspaceError::Stale { .. })
    ));
    assert_eq!(
        Package::open(&root.path().join("笔记.wemd"))
            .unwrap()
            .assets
            .len(),
        1
    );
}

#[test]
fn a_file_from_outside_is_collected_into_a_folder_and_indexed() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let source = outside.path().join("随便叫什么.wemd");
    package("d-c", "草稿", "收录进来的正文")
        .save(&source)
        .unwrap();
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    let (collected, landed) = workspace.collect("资料", &source).unwrap();
    assert_eq!(landed, "资料/草稿.wemd", "交回它落下的相对路径");
    assert_eq!(collected.document.id, "d-c");
    assert!(!source.exists(), "源文件移走了");
    assert!(
        root.path().join("资料").join("草稿.wemd").is_file(),
        "目标文件夹不在就建出来，文件名按标题"
    );

    // 下一次扫描把它收进索引：清单和搜索都找得到
    assert_eq!(workspace.scan().unwrap().indexed, vec!["d-c"]);
    assert_eq!(paths(&workspace), vec!["资料/草稿.wemd"]);
    assert_eq!(
        workspace.index().doc_of_block("d-c-p").unwrap().as_deref(),
        Some("d-c")
    );
    let hits = workspace.index().search("收录进来", None, 50).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].doc_id, "d-c");
    assert_eq!(hits[0].body, "收录进来的正文");
    assert_eq!(workspace.open_document("d-c").unwrap(), collected);
}

#[test]
fn a_collection_that_fails_leaves_the_source_file_alone() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let source = outside.path().join("草稿.wemd");
    package("d-c", "草稿", "正文").save(&source).unwrap();
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    let bad_folder = workspace.collect("..", &source).unwrap_err();
    assert!(
        matches!(bad_folder, WorkspaceError::BadFolder { .. }),
        "{bad_folder}"
    );
    assert!(source.is_file(), "目标文件夹不合法，源文件不动");
    assert!(
        workspace.index().docs().unwrap().is_empty(),
        "索引里什么都没多"
    );

    let missing = workspace
        .collect("资料", &outside.path().join("没有.wemd"))
        .unwrap_err();
    assert!(matches!(missing, WorkspaceError::Missing(_)), "{missing}");
}

/// 同一篇文档（同一个文档 ID）已经在工作空间里：不收第二份，也不拿源文件去盖它
#[test]
fn collecting_a_document_already_in_the_workspace_is_refused() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    save(
        root.path(),
        "资料/草稿.wemd",
        &package("d-c", "草稿", "库里那一份"),
    );
    workspace.scan().unwrap();

    let source = outside.path().join("另一份.wemd");
    package("d-c", "草稿", "外面那份旧的")
        .save(&source)
        .unwrap();

    let error = workspace.collect("资料", &source).unwrap_err();
    assert!(
        matches!(error, WorkspaceError::AlreadyCollected { ref doc_id, .. } if doc_id == "d-c"),
        "{error}"
    );
    assert!(source.is_file(), "被拒的收录不动源文件");
    assert_eq!(
        Package::open(&root.path().join("资料").join("草稿.wemd"))
            .unwrap()
            .doc
            .children[0]
            .content
            .as_deref(),
        Some("库里那一份"),
        "库里那一份没被盖掉"
    );
}

/// 目标文件夹里同名的是别的文档：得到序号，不覆盖
#[test]
fn collecting_a_second_document_with_the_same_title_gets_a_number() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    save(
        root.path(),
        "资料/草稿.wemd",
        &package("d-a", "草稿", "先来的"),
    );
    workspace.scan().unwrap();

    let source = outside.path().join("随便叫什么.wemd");
    package("d-c", "草稿", "后来的").save(&source).unwrap();
    let (collected, landed) = workspace.collect("资料", &source).unwrap();
    assert_eq!(collected.document.id, "d-c");
    assert_eq!(landed, "资料/草稿 (2).wemd", "同名别的文档不覆盖，往后排");
    assert_eq!(
        Package::open(&root.path().join("资料").join("草稿.wemd"))
            .unwrap()
            .doc
            .children[0]
            .content
            .as_deref(),
        Some("先来的"),
        "原来那一篇一个字没动"
    );
}

/// 盘上已经有一个同名的文件（同一个文档 ID，但没进索引）：不覆盖它，源文件留在原处
#[test]
fn collecting_never_overwrites_a_file_already_at_the_target() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    // 盘上有一份别的工具放进来的同一篇（没扫过，所以不在索引里）
    save(
        root.path(),
        "资料/草稿.wemd",
        &package("d-c", "草稿", "盘上原有的"),
    );

    let source = outside.path().join("草稿.wemd");
    package("d-c", "草稿", "这次收的").save(&source).unwrap();
    let error = workspace.collect("资料", &source).unwrap_err();
    assert!(matches!(error, WorkspaceError::Move { .. }), "{error}");
    assert!(source.is_file(), "被拒的收录不动源文件");
    assert_eq!(
        Package::open(&root.path().join("资料").join("草稿.wemd"))
            .unwrap()
            .doc
            .children[0]
            .content
            .as_deref(),
        Some("盘上原有的"),
        "目标位置原有的文件不被覆盖"
    );
}

/// 块 ID 和索引里别的文档撞了：扫描会跳过这一篇，所以在文件还没搬的时候拒，点名撞的块和那篇
#[test]
fn collecting_a_document_whose_block_id_is_taken_is_refused_at_the_source() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    save(root.path(), "甲.wemd", &package("d-a", "甲", "另一篇"));
    workspace.scan().unwrap();

    let text = "{\"id\":\"d-c\",\"type\":\"doc\",\"title\":\"草稿\",\"children\":[\n  {\"id\":\"d-a-p\",\"type\":\"paragraph\",\"content\":\"撞了 ID\"}\n]}\n";
    let source = outside.path().join("草稿.wemd");
    Package::new(parse(text).unwrap()).save(&source).unwrap();

    let error = workspace.collect("资料", &source).unwrap_err();
    assert!(
        matches!(
            &error,
            WorkspaceError::BlockConflict(BlockConflict { block_id, doc, owner })
                if block_id == "d-a-p"
                    && doc == &BlockRef {
                        doc_id: "d-c".to_string(),
                        path: None,
                    }
                    && owner == &BlockRef {
                        doc_id: "d-a".to_string(),
                        path: Some("甲.wemd".to_string()),
                    }
        ),
        "{error}"
    );
    assert_eq!(
        error.to_string(),
        "文档 d-c 里的块 d-a-p 和 甲.wemd 里已有的块撞了 ID，同一个工作空间里块 ID 不能重复",
        "没搬进去的这篇只知道文档 ID，那边知道路径就打路径"
    );
    assert!(source.is_file(), "被拒的收录不动源文件");
    assert!(!root.path().join("资料").exists(), "目标文件夹都没建");
    assert_eq!(paths(&workspace), vec!["甲.wemd"], "索引里什么都没多");
}

/// 树不合块规则（段落里塞子块）：保存也过不了这一关，收录同样在原处拒
#[test]
fn collecting_a_tree_that_breaks_the_block_rules_is_refused_at_the_source() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    let text = "{\"id\":\"d-c\",\"type\":\"doc\",\"title\":\"草稿\",\"children\":[\n  {\"id\":\"d-c-p\",\"type\":\"paragraph\",\"content\":\"外层\",\"children\":[\n    {\"id\":\"d-c-p2\",\"type\":\"paragraph\",\"content\":\"塞进来的\"}\n  ]}\n]}\n";
    let source = outside.path().join("草稿.wemd");
    Package::new(parse(text).unwrap()).save(&source).unwrap();

    let error = workspace.collect("资料", &source).unwrap_err();
    assert!(
        matches!(error, WorkspaceError::Op { .. }),
        "不合规则的树按操作错误报: {error}"
    );
    assert!(source.is_file(), "被拒的收录不动源文件");
    assert!(!root.path().join("资料").exists(), "目标文件夹都没建");
}

/// 改的那篇里塞进一个别的文档已经占着的块 ID：存盘之前就拒，点名两篇文档和那个
/// 块 ID；文件一个字节没动，索引也没变
#[test]
fn editing_with_a_block_id_taken_by_another_document_names_both_documents() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "另一篇"));
    save(root.path(), "乙.wemd", &package("d-b", "乙", "这一篇"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();
    let before = std::fs::read(root.path().join("乙.wemd")).unwrap();

    let error = workspace
        .edit("d-b", None, |tree| {
            insert(
                tree,
                Position::default(),
                paragraph("d-a-p", "撞了 ID 的段落"),
            )
        })
        .unwrap_err();
    assert!(
        matches!(
            &error,
            WorkspaceError::BlockConflict(BlockConflict { block_id, doc, owner })
                if block_id == "d-a-p"
                    && doc == &BlockRef {
                        doc_id: "d-b".to_string(),
                        path: Some("乙.wemd".to_string()),
                    }
                    && owner == &BlockRef {
                        doc_id: "d-a".to_string(),
                        path: Some("甲.wemd".to_string()),
                    }
        ),
        "{error}"
    );
    assert_eq!(
        std::fs::read(root.path().join("乙.wemd")).unwrap(),
        before,
        "被拒的编辑没改文件一个字节"
    );
    assert_eq!(
        workspace.index().doc_of_block("d-a-p").unwrap().as_deref(),
        Some("d-a"),
        "原来那篇还占着这个块"
    );
    assert_eq!(
        workspace.index().doc_of_block("d-b-p").unwrap().as_deref(),
        Some("d-b")
    );
    assert_eq!(
        workspace.scan().unwrap(),
        Scan {
            unchanged: 2,
            ..Scan::default()
        },
        "文件没变，扫描无事可做，也没有冲突残留"
    );
}

/// 磁盘上两篇文档用了同一个块 ID：先扫到的那篇进索引，后一篇记进 conflicts，别的文档
/// 照常进索引
#[test]
fn two_documents_sharing_a_block_id_are_reported_and_the_others_still_index() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "a.wemd", &package("d-a", "甲", "甲的段落"));
    let shared = "{\"id\":\"d-b\",\"type\":\"doc\",\"title\":\"乙\",\"children\":[\n  {\"id\":\"d-a-p\",\"type\":\"paragraph\",\"content\":\"乙的段落\"}\n]}\n";
    save(root.path(), "b.wemd", &Package::new(parse(shared).unwrap()));
    save(root.path(), "c.wemd", &package("d-c", "丙", "丙的段落"));

    let workspace = workspace(root.path());
    let scan = workspace.scan().unwrap();
    assert_eq!(
        scan.conflicts,
        vec![BlockConflict {
            block_id: "d-a-p".to_string(),
            doc: BlockRef {
                doc_id: "d-b".to_string(),
                path: Some("b.wemd".to_string()),
            },
            owner: BlockRef {
                doc_id: "d-a".to_string(),
                path: Some("a.wemd".to_string()),
            },
        }]
    );
    let mut indexed = scan.indexed;
    indexed.sort();
    assert_eq!(indexed, vec!["d-a", "d-c"], "坏的那篇不挡别的文档");
    assert_eq!(paths(&workspace), vec!["a.wemd", "c.wemd"]);
    assert_eq!(
        workspace.index().doc_of_block("d-a-p").unwrap().as_deref(),
        Some("d-a")
    );
}

/// 同一篇文档换了路径、正文也改了，却撞上别的文档的块 ID：扫描跳过它、记进
/// conflicts，旧路径上原来登记的行不能跟着删掉
#[test]
fn a_conflicting_document_moved_away_keeps_its_old_index_rows() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "a.wemd", &package("d-a", "甲", "甲的段落"));
    save(root.path(), "b.wemd", &package("d-b", "乙", "乙的段落"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    std::fs::remove_file(root.path().join("b.wemd")).unwrap();
    let moved = "{\"id\":\"d-b\",\"type\":\"doc\",\"title\":\"乙\",\"children\":[\n  {\"id\":\"d-a-p\",\"type\":\"paragraph\",\"content\":\"换了块 ID 的新版\"}\n]}\n";
    save(root.path(), "c.wemd", &Package::new(parse(moved).unwrap()));

    let scan = workspace.scan().unwrap();
    assert_eq!(
        scan.conflicts,
        vec![BlockConflict {
            block_id: "d-a-p".to_string(),
            doc: BlockRef {
                doc_id: "d-b".to_string(),
                path: Some("c.wemd".to_string()),
            },
            owner: BlockRef {
                doc_id: "d-a".to_string(),
                path: Some("a.wemd".to_string()),
            },
        }]
    );
    assert!(scan.removed.is_empty(), "旧路径消失也要保留它原来的索引行");
    assert_eq!(paths(&workspace), vec!["a.wemd", "b.wemd"]);
    assert_eq!(
        workspace.index().doc_of_block("d-b-p").unwrap().as_deref(),
        Some("d-b")
    );
}

/// 同一进程里一篇单文件文档的保存与知识库收录撞在一起：按路径的锁让它们串行。
/// 保存先走 → 收录落位的是新版；收录先走 → 保存按找不到源文件拒绝。两种都不丢写
#[test]
fn a_standalone_save_racing_with_collect_loses_neither_write() {
    for round in 0..6 {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let source = outside.path().join("草稿.wemd");
        let mut original = package("d-c", "草稿", "初版正文");
        // 大一点的资源让拷贝与校验有可观察的耗时，两次操作真的能交叠
        original.put_asset(vec![0xA5; 256 * 1024], Some("application/octet-stream"));
        original.save(&source).unwrap();
        let first = standalone::open(&source).unwrap();
        let mut second = first.document.clone();
        second.children[0].content = Some("改过的二版".to_string());
        let workspace = workspace(root.path());
        let barrier = std::sync::Barrier::new(2);

        let (save_result, collect_result) = std::thread::scope(|scope| {
            let saver = scope.spawn(|| {
                barrier.wait();
                standalone::save(&source, second.clone(), &first.version)
            });
            let collector = scope.spawn(|| {
                barrier.wait();
                workspace.collect("资料", &source)
            });
            (saver.join().unwrap(), collector.join().unwrap())
        });

        let (_, landed_path) = collect_result.expect("收录总该成功");
        assert!(!source.exists(), "第 {round} 轮：源文件已被收录移走");
        let landed = Package::open(&root.path().join(&landed_path)).unwrap();
        match save_result {
            Ok(saved) => {
                assert_eq!(saved.document, second, "第 {round} 轮：保存交回新版");
                assert_eq!(
                    landed.doc, second,
                    "第 {round} 轮：收录落位的是保存后的新版"
                );
            }
            Err(error) => {
                assert!(
                    matches!(
                        error,
                        StandaloneError::Missing(_) | StandaloneError::Stale { .. }
                    ),
                    "第 {round} 轮：被收录抢先时保存只能报找不到或版本不符: {error}"
                );
                assert_eq!(
                    landed.doc, first.document,
                    "第 {round} 轮：收录落位的是初版"
                );
            }
        }
    }
}

/// 一次插一批块：整批一版落盘、一次进索引；下一遍扫描看到文件没变，不再重算
#[test]
fn a_batch_of_blocks_is_saved_and_indexed_in_one_go() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "原来的一段"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();

    let before = hash_on_disk(root.path(), "甲.wemd");
    let snapshot = workspace
        .edit("d-a", Some(&before), |tree| {
            insert_many(
                tree,
                Position::default(),
                vec![
                    paragraph("p2", "second apple"),
                    paragraph("p3", "third banana"),
                    paragraph("p4", "fourth cherry"),
                ],
            )
        })
        .unwrap();
    let ids: Vec<&str> = snapshot
        .document
        .children
        .iter()
        .map(|node| node.id.as_str())
        .collect();
    assert_eq!(ids, ["d-a-p", "p2", "p3", "p4"]);
    assert_eq!(
        Package::open(&root.path().join("甲.wemd")).unwrap().doc,
        snapshot.document,
        "整批一次落到文件里"
    );
    for block in ["d-a-p", "p2", "p3", "p4"] {
        assert_eq!(
            workspace.index().doc_of_block(block).unwrap().as_deref(),
            Some("d-a"),
            "块 {block} 进了索引"
        );
    }
    let hits = workspace.index().search("banana", None, 50).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].block_id, "p3");
    assert_eq!(
        workspace.scan().unwrap(),
        Scan {
            unchanged: 1,
            ..Scan::default()
        },
        "一次存盘、一次重建索引，扫描不用再补"
    );
}

/// 批插的版本旧了或者批里有重复 ID：文件和索引都不动
#[test]
fn a_batch_with_a_stale_version_or_a_duplicate_id_writes_nothing() {
    let root = tempfile::tempdir().unwrap();
    save(root.path(), "甲.wemd", &package("d-a", "甲", "原来的一段"));
    let workspace = workspace(root.path());
    workspace.scan().unwrap();
    let on_disk = Package::open(&root.path().join("甲.wemd")).unwrap();

    let stale = workspace
        .edit("d-a", Some("不是这一版的哈希"), |tree| {
            insert_many(tree, Position::default(), vec![paragraph("p2", "二")])
        })
        .unwrap_err();
    assert!(matches!(stale, WorkspaceError::Stale { .. }), "{stale}");

    let duplicate = workspace
        .edit("d-a", None, |tree| {
            insert_many(
                tree,
                Position::default(),
                vec![paragraph("p2", "二"), paragraph("p2", "又一个")],
            )
        })
        .unwrap_err();
    assert!(
        matches!(
            &duplicate,
            WorkspaceError::Op {
                source: OpError::DuplicateId(id),
                ..
            } if id == "p2"
        ),
        "{duplicate}"
    );

    assert_eq!(
        Package::open(&root.path().join("甲.wemd")).unwrap(),
        on_disk,
        "两次被拒的批插都没碰文件"
    );
    assert_eq!(workspace.index().doc_of_block("p2").unwrap(), None);
    assert_eq!(
        workspace.scan().unwrap(),
        Scan {
            unchanged: 1,
            ..Scan::default()
        }
    );
}
