//! 依赖的硬约定，两条：内核不认识接口层；agent 的各模块只经允许的路径互相认识。
//!
//! wem-protocol 住着两端共用的形状（线上事件、快照、配置文件原样）。内核拿它当
//! 依赖，就等于让自己的类型跟着协议走——协议为了界面改一个字段，内核跟着编译不过。
//! 所以每一段词汇都是两份：内核自己一份，daemon 投影一份。
//!
//! 模块之间（设计篇第五节的允许表）：同一个 crate 里编译器看不见层，下层引用了
//! 上层、平级的两个互相认识，都只能靠这条测试红。抓的是源码里的路径：crate::agent::
//! <模块>，以及 super::<模块>（含 super::super::<模块>）——tools 曾经经 super::sessions
//! 摸到会话层，只查绝对路径抓不到这种。只看正式代码：一个模块的测试本来就要把
//! 别的模块装进来跑场景，不算依赖

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;

/// 读 Cargo.toml 原文，只看代码部分（# 之后的注释不算）。
#[test]
fn agent_kernel_does_not_depend_on_the_wire_crate() {
    let manifest = include_str!("../Cargo.toml");
    let offenders: Vec<&str> = manifest
        .lines()
        .map(|line| line.split('#').next().unwrap_or_default())
        .filter(|code| code.contains("wem-protocol"))
        .collect();
    assert!(
        offenders.is_empty(),
        "接口对象不许住进内核：crates/wem-agent 的依赖清单里出现了 wem-protocol（{offenders:?}）——\
         内核要用什么，在自己这一侧定义，daemon 负责投影"
    );
}

// ─── 模块级允许表 ────────────────────────────────────────────────

/// 受约束的模块可以引用的兄弟模块（设计篇第五节）。None = 这个模块不在表里，
/// 对兄弟模块没有硬约束（sessions 是产品，认识所有人；hook、process、tasks 同）
fn allowed(module: &str) -> Option<&'static [&'static str]> {
    match module {
        "catalog" => Some(&["config", "kind"]),
        "prompt" => Some(&[]),
        "storage" => Some(&[]),
        "context" => Some(&["prompt", "storage", "catalog", "config"]),
        "tools" => Some(&["storage", "prompt", "process"]),
        "assembly" => Some(&[
            "catalog", "prompt", "storage", "context", "tools", "config", "kind",
        ]),
        _ => None,
    }
}

/// 表里点过名的模块：组件七个，加上谁都可以用的两个词汇模块 config 与 kind。
/// 其余顶层文件（message、events、permission 这类全 crate 共用的词汇）不在表里，
/// 引用它们不算跨模块
const NAMED_MODULES: &[&str] = &[
    "assembly", "catalog", "config", "context", "kind", "process", "prompt", "sessions", "storage",
    "tools",
];

/// 一个文件属于哪个一级模块：顶层 mod.rs 是模块根，不算；顶层文件按文件名
fn module_of(relative: &Path) -> Option<String> {
    let mut components = relative.components();
    let head = components
        .next()?
        .as_os_str()
        .to_string_lossy()
        .into_owned();
    if components.next().is_none() && head == "mod" {
        return None;
    }
    Some(head)
}

/// 文件的模块在 agent 之下有几层：sessions/registry.rs 是 2，sessions/session/mod.rs
/// 也是 2（mod.rs 不算一层）。super:: 每写一次上一层，爬到第 0 层时后面那个名字
/// 才是一级模块
fn depth_under_agent(relative: &Path) -> usize {
    let components: Vec<_> = relative.components().collect();
    let is_mod_file = components
        .last()
        .is_some_and(|last| last.as_os_str() == "mod.rs");
    components.len() - usize::from(is_mod_file)
}

/// 正式代码：顶层的 #[cfg(test)] mod … 整块起全是测试，不扫
fn production_source(source: &str) -> &str {
    match source.find("\n#[cfg(test)]\nmod ") {
        Some(tests_start) => &source[..tests_start],
        None => source,
    }
}

/// 文件里引用到的一级模块：crate::agent::<模块>；super::…::<模块> 按向上爬的层数
/// 折算——只有爬到 agent 这一层的那个名字才算跨模块引用（super::assembly 在 context/
/// 里指的是它自己的子模块，不是配方）
fn referenced_modules(source: &str, depth: usize) -> BTreeSet<String> {
    let named: BTreeSet<&str> = NAMED_MODULES.iter().copied().collect();
    let absolute = Regex::new(r"crate::agent::([a-z_][a-z0-9_]*)").expect("合法的正则");
    let relative = Regex::new(r"((?:super::)+)([a-z_][a-z0-9_]*)").expect("合法的正则");
    absolute
        .captures_iter(source)
        .filter_map(|caps| caps.get(1))
        .chain(relative.captures_iter(source).filter_map(|caps| {
            let climbs = caps[1].matches("super::").count();
            (depth == climbs).then(|| caps.get(2)).flatten()
        }))
        .filter_map(|name| named.get(name.as_str()).map(|name| (*name).to_string()))
        .collect()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("目录可读") {
        let path = entry.expect("目录项可读").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn agent_modules_reference_only_what_the_table_allows() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("agent");
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    files.sort();

    let mut violations = Vec::new();
    for file in files {
        let relative = file.strip_prefix(&root).expect("文件在 src/agent 下");
        let Some(module) = module_of(relative) else {
            continue;
        };
        let source = fs::read_to_string(&file).expect("源码可读");
        let depth = depth_under_agent(relative);
        for target in referenced_modules(production_source(&source), depth) {
            if target == module {
                continue;
            }
            let allowed_set = allowed(&module);
            let is_violation = match (&allowed_set, target.as_str()) {
                // 产品不许被任何模块引用；配方只许产品引用
                (Some(_), "sessions") => true,
                (_, "assembly") if module != "sessions" => true,
                (Some(set), _) => !set.contains(&target.as_str()),
                (None, _) => false,
            };
            if is_violation {
                let shown = allowed_set
                    .map(|set| format!("{set:?}"))
                    .unwrap_or_else(|| "不限（产品）".to_string());
                violations.push(format!(
                    "{} → {} → 允许集 {}",
                    relative.display(),
                    target,
                    shown
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "模块越过了允许表（设计篇第五节）：\n{}",
        violations.join("\n")
    );
}
