//! 生成两个前端共用的机器约定常量。
//!
//! 端口这类「这台机器怎么摆」的约定不在协议层，前端又引不到 Rust 常量，过去只能各抄一份；
//! 这个程序把 wem-layout 的常量落成 TS 常量，前端从这里取，改端口改一处就够。
//!
//! 协议形状那份由 wem-protocol 的 gen-ts 产出，两个程序写同一个生成目录、各删自己产出的
//! 那一份：目录是同一个，谁都不许把别人的删掉。bin 名与它不同（gen-ts 归协议那边），
//! 否则两个包里同名的可执行文件会在 target 下撞在一起。

use std::path::{Path, PathBuf};

use wem_layout::{DEFAULT_PORT, DEV_PORT_OFFSET};

/// 本程序产出的文件名（清空与 -Check 都以它为准）
const OUTPUT_FILE_NAME: &str = "layoutConstants.ts";

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(first) = args.next() else {
        eprintln!("usage: gen-layout-ts <output-dir> [<output-dir> ...]");
        std::process::exit(2);
    };
    let dirs = std::iter::once(PathBuf::from(first)).chain(args.map(PathBuf::from));

    // 与 wem-protocol 的 protocolConstants.ts 同一个形状：文件头一行说明来历，其余只有常量
    let source = format!(
        "// This file was generated from wem-layout. Do not edit manually.\n\
         export const DEFAULT_PORT = {DEFAULT_PORT};\n\
         export const DEV_PORT_OFFSET = {DEV_PORT_OFFSET};\n"
    );
    for dir in dirs {
        if let Err(error) = write_constants(&dir, &source) {
            eprintln!(
                "generate layout constants to {} failed: {error}",
                dir.display()
            );
            std::process::exit(1);
        }
    }
}

/// 写这一份常量。同一个目录里还有协议那边的生成物，除了自己的文件什么都不碰
fn write_constants(dir: &Path, source: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(OUTPUT_FILE_NAME), source)
}
