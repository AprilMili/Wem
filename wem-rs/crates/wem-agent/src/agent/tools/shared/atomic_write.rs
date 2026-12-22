//! 原子写：同目录临时文件 + rename。落盘要么整份新的、要么整份旧的——半截文件
//! 不会出现；写失败时临时文件随 drop 删掉。fs.write 与 write_file 共用这一份，
//! io 错误原样交出，由调用方翻成自己那一侧的说法

use std::io::Write as _;
use std::path::Path;

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    // 只写文件名的相对路径，parent() 是空串而不是 None：临时文件不能建在空目录里
    let dir = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(bytes)?;
    temp.flush()?;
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

        atomic_write(&target, b"content").expect("写成功");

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

        assert!(atomic_write(&target, b"x").is_err());

        assert_eq!(
            entry_names(dir.path()),
            vec!["as-dir".to_string()],
            "失败的写入不许留残骸"
        );
    }
}
