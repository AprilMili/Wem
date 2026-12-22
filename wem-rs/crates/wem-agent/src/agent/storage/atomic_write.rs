//! 原子写：同目录临时文件 + rename。数据刷到磁盘之后才改名，落盘要么整份新的、
//! 要么整份旧的——半截文件不会出现；写失败时临时文件随 drop 删掉。
//!
//! 全仓只有这一份：编辑工具写用户文件、快照存原文与 manifest、指纹存储写穿都
//! 走它。io 错误原样交出，由调用方翻成自己那一侧的说法

use std::io::Write as _;
use std::path::Path;

/// 「索引指向的内容一定已在盘上」靠这里的 sync_all：manifest、恢复意向这类索引
/// 先于内容落盘的话，断电后索引会指向一个空文件
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // 只写文件名的相对路径，parent() 是空串而不是 None：临时文件不能建在空目录里
    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    // 临时名由 tempfile 生成（唯一）——拼一个固定名字时，两个写者会互相踩掉对方
    // 半写的临时文件，目标文件反而坏得更彻底
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    // PersistError 里还抱着临时文件：只取 io 错误交出去，文件随它一起 drop 删掉
    temp.persist(path).map_err(|error| error.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry_names(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect()
    }

    /// 原子写：写成之后目录里只剩目标文件（临时文件已 rename 掉）
    #[test]
    fn atomic_write_leaves_no_temp_file_behind() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("x.txt");

        write_atomic(&target, b"content").expect("写成功");

        assert_eq!(
            entry_names(dir.path()),
            vec!["x.txt".to_string()],
            "不许残留临时文件"
        );
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "content");
    }

    /// 写不进去（目标是个目录）：报错，临时文件也不留在目录里
    #[test]
    fn a_failed_write_leaves_no_temp_file_behind() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("as-dir");
        std::fs::create_dir(&target).unwrap();

        assert!(write_atomic(&target, b"x").is_err());

        assert_eq!(
            entry_names(dir.path()),
            vec!["as-dir".to_string()],
            "失败的写入不许留残骸"
        );
    }

    /// 中途死掉时目标仍是整份旧的：先写的那份不会被半截新内容盖掉
    #[test]
    fn a_write_over_an_existing_file_replaces_it_whole() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let target = dir.path().join("state.json");
        write_atomic(&target, b"{\"v\":1}").unwrap();

        write_atomic(&target, b"{\"v\":2}").unwrap();

        assert_eq!(std::fs::read_to_string(&target).unwrap(), "{\"v\":2}");
        assert_eq!(entry_names(dir.path()), vec!["state.json".to_string()]);
    }
}
