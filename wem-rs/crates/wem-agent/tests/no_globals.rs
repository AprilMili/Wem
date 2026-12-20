//! 没有进程级可变状态：OnceLock、static mut、set_var 只允许出现在 daemon 的初始化里。
//!
//! 组件靠参数拿到 shell、数据根这类环境事实，不靠进程级的全局；一旦有人图省事加回
//! 一个 OnceLock 缓存或 set_var，并行用例就会互相打乱、产品的行为也会跟着装配顺序走。
//! src/tests/ 是测试专用代码，不在其列；集成测试在 tests/ 下，不扫

use std::fs;
use std::path::{Path, PathBuf};

/// 出现即失败的写法，以及它为什么不行
const FORBIDDEN: &[(&str, &str)] = &[
    (
        "OnceLock",
        "进程级的一次性初始化：环境事实应由调用方当参数传",
    ),
    ("static mut", "无同步的可变全局"),
    ("set_var(", "改进程环境变量：读的一方拿到的值取决于谁先跑"),
];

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
fn agent_sources_have_no_process_level_mutable_state() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    for entry in fs::read_dir(&src).expect("src 可读") {
        let path = entry.expect("目录项可读").path();
        if path.is_dir() && path.file_name().is_some_and(|name| name == "tests") {
            continue;
        }
        if path.is_dir() {
            rust_files(&path, &mut files);
        }
    }
    files.sort();

    let mut offenders = Vec::new();
    for file in &files {
        let source = fs::read_to_string(file).expect("源码可读");
        for (index, line) in source.lines().enumerate() {
            for (pattern, why) in FORBIDDEN {
                if line.contains(pattern) {
                    offenders.push(format!(
                        "{}:{}: {}（{}）",
                        file.display(),
                        index + 1,
                        line.trim(),
                        why
                    ));
                }
            }
        }
    }

    assert!(
        offenders.is_empty(),
        "wem-agent 的 src 里不许有进程级可变状态（设计篇第五节第 4 条）：\n{}",
        offenders.join("\n")
    );
}
