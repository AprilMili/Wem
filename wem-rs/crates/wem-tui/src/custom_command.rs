//! 自定义斜杠命令：.wem/commands 下的 markdown 文件（可选 frontmatter + 模板
//! 正文）读成命令表，$ARGUMENTS 由调用方展开。

/// 自定义斜杠命令（markdown 文件：可选 frontmatter + 模板正文）
pub(crate) struct CustomCommand {
    pub name: String,
    pub desc: String,
    pub template: String,
}

/// 自定义命令目录：文件夹级 + 用户级（同名时文件夹级优先——离任务更近的定义赢）。
/// 文件夹级目录基于会话工作目录（-C 换文件夹时跟着走，不认进程 cwd）；
/// 用户级走 paths::data_root（认 WEM_DATA_ROOT 与 dev 根，不手拼 ~/.wem）
fn custom_command_dirs(working_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    vec![
        working_dir.join(".wem").join("commands"),
        wem_layout::data_root().join("commands"),
    ]
}

/// 命令文件的 (路径, 修改时刻) 签名：两个签名相同就不必重读盘——命令输入
/// 期间每次按键都会走到刷新
pub(crate) fn command_files_signature(
    working_dir: &std::path::Path,
) -> Vec<(std::path::PathBuf, Option<std::time::SystemTime>)> {
    let mut sig = Vec::new();
    for dir in custom_command_dirs(working_dir) {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|e| e == "md") {
                    let mtime = entry.metadata().and_then(|m| m.modified()).ok();
                    sig.push((path, mtime));
                }
            }
        }
    }
    sig
}

/// 解析一个命令文件：frontmatter（description / argument-hint）+ 正文模板。
/// name = 文件名去扩展；正文空返回 None（空模板命令无意义）。
fn parse_custom_command(path: &std::path::Path) -> Option<CustomCommand> {
    let raw = std::fs::read_to_string(path).ok()?;
    // Windows 编辑器默认 CRLF：统一 LF，否则 frontmatter 首行 "---\r\n" 匹配不上，
    // 整块 frontmatter 会被当正文发给模型
    let raw = raw.replace("\r\n", "\n");
    let name = path.file_stem()?.to_string_lossy().into_owned();
    let (front, body) = match raw.strip_prefix("---\n") {
        Some(rest) => match rest.find("\n---") {
            Some(end) => (
                &rest[..end],
                rest[end + 4..].trim_start_matches('\n').to_string(),
            ),
            None => ("", raw.clone()),
        },
        None => ("", raw.clone()),
    };
    if body.trim().is_empty() {
        return None;
    }
    // frontmatter 只认单行 description:（不引 yaml 依赖）
    let mut desc = String::new();
    for line in front.lines() {
        if let Some(v) = line.strip_prefix("description:") {
            desc = v.trim().to_string();
        }
    }
    Some(CustomCommand {
        name: format!("/{name}"),
        desc,
        template: body,
    })
}

/// 读全部自定义命令（文件夹级覆盖用户级同名；目录不存在 = 空贡献）。
/// working_dir = 会话工作目录（文件夹级命令的锚点）
pub(crate) fn load_custom_commands(working_dir: &std::path::Path) -> Vec<CustomCommand> {
    let mut out: Vec<CustomCommand> = Vec::new();
    for dir in custom_command_dirs(working_dir).into_iter().rev() {
        // 用户级先入列（rev 后文件夹级后入，同名列内去重保留后者 = 文件夹级优先）
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "md")
                && let Some(cmd) = parse_custom_command(&path)
            {
                out.retain(|c| c.name != cmd.name);
                out.push(cmd);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_frontmatter_and_body() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let p = dir.path().join("review.md");
        std::fs::write(&p, "---\ndescription: 审查改动\n---\n请审查 $ARGUMENTS").unwrap();
        let c = parse_custom_command(&p).unwrap();
        assert_eq!(c.name, "/review");
        assert_eq!(c.desc, "审查改动");
        assert_eq!(c.template, "请审查 $ARGUMENTS");

        // 无 frontmatter
        std::fs::write(&p, "直接正文").unwrap();
        let c = parse_custom_command(&p).unwrap();
        assert_eq!(c.desc, "");
        assert_eq!(c.template, "直接正文");

        // CRLF 行尾（Windows 编辑器默认）：frontmatter 照常识别，正文不带 \r
        std::fs::write(
            &p,
            "---\r\ndescription: 审查改动\r\n---\r\n请审查 $ARGUMENTS",
        )
        .unwrap();
        let c = parse_custom_command(&p).unwrap();
        assert_eq!(c.desc, "审查改动");
        assert_eq!(c.template, "请审查 $ARGUMENTS");

        // 空正文：不成为命令
        std::fs::write(&p, "---\ndescription: x\n---\n").unwrap();
        assert!(parse_custom_command(&p).is_none());
    }
}
