//! 把文档写成 wemd 的字节：清单、正文的规范形式、资源、认不出的条目；写文件时原子替换。
//!
//! 写是严格的：同一篇文档永远写出同一串字节。正文的规范形式由 body 打印。

use std::io::Write;
use std::path::{Path, PathBuf};

use crate::archive::{self, ArchiveEntry, ArchiveError};
use crate::document::Document;
use crate::manifest::{MANIFEST_ENTRY, Manifest, TEXT_ENTRY};

#[derive(Debug, thiserror::Error)]
pub enum WriteError {
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error("{} 不是一个具体的文件路径", .0.display())]
    NotAFile(PathBuf),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Document {
    /// 写成 wemd 的字节。
    pub fn to_bytes(&self) -> Result<Vec<u8>, WriteError> {
        let manifest = Manifest {
            text: TEXT_ENTRY.to_string(),
            unknown: self.unrecognized().manifest_keys.clone(),
        };
        let mut entries = vec![
            ArchiveEntry {
                name: MANIFEST_ENTRY.to_string(),
                bytes: manifest.to_text().into_bytes(),
                compressed: true,
            },
            ArchiveEntry {
                name: TEXT_ENTRY.to_string(),
                bytes: self.text().into_bytes(),
                compressed: true,
            },
        ];
        // 资源按 ID 排，只存不压：图片、音视频已经是压过的，再压一遍只费 CPU
        entries.extend(self.assets().iter().map(|(id, asset)| ArchiveEntry {
            name: id.entry_name(&asset.extension),
            bytes: asset.bytes.clone(),
            compressed: false,
        }));
        entries.extend(self.unrecognized().entries.iter().cloned());
        Ok(archive::write(&entries)?)
    }

    /// 存成文件。先写同目录下的临时文件（唯一名），写完再改名替换原文件；中途失败时
    /// 原文件完好，临时文件随句柄删掉。
    pub fn save(&self, path: &Path) -> Result<(), WriteError> {
        if path.file_name().is_none() {
            return Err(WriteError::NotAFile(path.to_path_buf()));
        }
        // 相对路径没有父目录：临时文件落在当前目录，和原文件同一处
        let directory = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let bytes = self.to_bytes()?;
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        temp.write_all(&bytes)?;
        // 落盘之后再改名：断电时不能出现「文件换名了、内容还在页缓存里」
        temp.as_file().sync_all()?;
        temp.persist(path).map_err(|error| error.error)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::*;
    use crate::tests::{NESTED, document};

    #[test]
    fn entries_are_ordered_and_only_the_text_is_compressed() {
        let asset_id =
            crate::AssetId::from_hex("9f2c7b04d1e6a3c85b0f7d2e4a69c1b3").expect("合法的 ID");
        let document = document(
            "{\"id\":\"d1\",\"type\":\"doc\",\"title\":\"\",\"children\":[\n  {\"id\":\"a1\",\"type\":\"image\",\"ref\":\"9f2c7b04d1e6a3c85b0f7d2e4a69c1b3\"}\n]}\n",
        );
        assert!(document.asset(&asset_id).is_none());
        let written = document.to_bytes().expect("写到内存不会失败");
        let entries = archive::read(&written).expect("刚写出来的包读得回来");
        let names: Vec<&str> = entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(
            names,
            vec![MANIFEST_ENTRY, TEXT_ENTRY],
            "清单在前，正文其后"
        );
        let compressed: Vec<bool> = entries.iter().map(|entry| entry.compressed).collect();
        assert_eq!(compressed, vec![true, true]);
        assert_eq!(
            entries[0].bytes.as_slice(),
            &b"{\"text\":\"doc.json\"}"[..],
            "清单是规范形式的一行"
        );
    }

    #[test]
    fn entries_written_by_other_tools_are_written_back_too() {
        let extra = ArchiveEntry {
            name: "notes/readme.txt".to_string(),
            bytes: "另一工具写的".as_bytes().to_vec(),
            compressed: true,
        };
        let bytes = crate::tests::pack(&[
            crate::tests::manifest_entry(),
            crate::tests::text_entry(NESTED),
            extra.clone(),
        ]);
        let written = Document::from_bytes(&bytes)
            .expect("包读得出来")
            .to_bytes()
            .expect("写到内存不会失败");
        let entries = archive::read(&written).expect("刚写出来的包读得回来");
        assert!(entries.contains(&extra), "认不出的条目要原样带回去");
    }

    #[test]
    fn save_replaces_the_file_whole_and_leaves_no_temp_file() {
        let document = document(NESTED);
        // 目录要活到测试结束：随作用域删掉
        let dir = tempfile::tempdir().expect("临时目录建不出来");
        let path = dir.path().join("笔记.wemd");
        document.save(&path).expect("文档存得下来");
        document.save(&path).expect("再存一次也不出错");
        assert_eq!(Document::open(&path).expect("刚存的文件读得回来"), document);
        let left: Vec<OsString> = std::fs::read_dir(dir.path())
            .expect("临时目录读得出来")
            .map(|entry| entry.expect("目录项读得出来").file_name())
            .collect();
        assert_eq!(
            left,
            vec![OsString::from("笔记.wemd")],
            "目录里只有这一个文件"
        );
    }
}
