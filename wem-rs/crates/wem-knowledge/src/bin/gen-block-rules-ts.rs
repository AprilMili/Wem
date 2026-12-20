//! 把块类型的规则表生成成 TypeScript 常量。前端判断拖拽、粘贴的落点时用它，不手抄一份。
//!
//! 用法：gen-block-rules-ts <output-dir> [<output-dir> ...]，由 scripts/gen-ts.ps1 调用。
//! 只写 blockRules.ts 一个文件，不动目录里别的生成物。

use std::path::PathBuf;

use wem_knowledge::tree::{BlockType, ChildRule};

fn main() {
    let dirs: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if dirs.is_empty() {
        eprintln!("usage: gen-block-rules-ts <output-dir> [<output-dir> ...]");
        std::process::exit(2);
    }
    let entries = BlockType::ALL
        .iter()
        .map(|block_type| {
            let rule = match block_type.spec().children {
                ChildRule::None => "none".to_string(),
                ChildRule::Any => "any".to_string(),
                ChildRule::Only(only) => only.as_str().to_string(),
            };
            format!("  {}: '{}',", block_type.as_str(), rule)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let source = format!(
        "// This file was generated from wem-knowledge. Do not edit manually.\n\
         /** 每种块类型能装什么子块：none 不装，any 装任意块，其余是它唯一能装的那种类型。文档根装任意块。 */\n\
         export const BLOCK_CHILDREN = {{\n{entries}\n}} as const;\n"
    );
    for dir in dirs {
        if let Err(error) = std::fs::write(dir.join("blockRules.ts"), &source) {
            eprintln!("generate block rules to {} failed: {error}", dir.display());
            std::process::exit(1);
        }
    }
}
