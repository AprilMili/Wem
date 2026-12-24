//! 包的 zip 外壳：条目的读写。
//!
//! 这里只管条目：给一组条目写出一个包，给一个包读出一组条目。哪个条目是清单、哪个是
//! 正文、哪些是资源，由 parse 和 write 判断，这一层不认识它们。
//!
//! 规范形式：时间戳固定为 1980 年 1 月 1 日（zip 能表示的最早时间。DateTime::default_for_write
//! 在不开 zip 的 time 特性时给的就是它），权限固定 644，不写附加字段。同一组条目打出来的
//! 字节完全相同。压缩后的字节可能随压缩库版本变化，所以逐字节一致只在同一个版本之间成立，
//! 解包之后条目的内容在任何版本下都一致。

use std::io::{Cursor, Read, Write};

use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

/// 一条条目解压之后的字节上限。资源是图片、音视频这类本来就在外面压过的文件，
/// 经由接口放进包的一份只有几 MB（一次传一个，WS 一帧默认最多 64 MiB，base64
/// 之后占掉四分之三）。再大的条目只可能来自别的工具写出来的畸形包或伪造的头：
/// 读它就是把整份文件读进内存，虚报的头能让一次 `open_file` 吃掉几 GB。
const MAX_ENTRY_BYTES: u64 = 32 * 1024 * 1024;

/// 一个包全部条目解压之后的字节上限。一篇笔记几十张几 MB 的图远到不了这里；
/// 它挡的是「包里塞上千个合规的条目」——每一条都过得了单条上限，加起来能把内存
/// 放大上千倍。
const MAX_TOTAL_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
    pub name: String,
    pub bytes: Vec<u8>,
    pub compressed: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("压缩包读写失败: {0}")]
    Zip(#[from] ZipError),
    #[error("读写压缩包时出错: {0}")]
    Io(#[from] std::io::Error),
    #[error("包里的条目 {name} 有 {size} 字节，超过一条 {limit} 字节的上限")]
    EntryTooLarge { name: String, size: u64, limit: u64 },
    #[error("包里条目解压之后一共超过 {limit} 字节（读到 {name} 时已到 {total} 字节）")]
    TotalTooLarge {
        name: String,
        total: u64,
        limit: u64,
    },
}

/// 把一组条目写成一个包。条目给的顺序就是它们在包里的顺序。
pub(super) fn write(entries: &[ArchiveEntry]) -> Result<Vec<u8>, ArchiveError> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for entry in entries {
        let method = if entry.compressed {
            CompressionMethod::Deflated
        } else {
            CompressionMethod::Stored
        };
        let options = SimpleFileOptions::default()
            .compression_method(method)
            .last_modified_time(DateTime::default_for_write())
            .unix_permissions(0o644);
        zip.start_file(&entry.name, options)?;
        zip.write_all(&entry.bytes)?;
    }
    Ok(zip.finish()?.into_inner())
}

/// 把一个包读成一组条目，顺序和包里一致。目录条目跳过。
///
/// 包的目录在文件末尾。文件被截断时找不到目录，整包报错，不会读出半个条目当成完整的。
/// 条目的头里写着未压缩大小，那份数不可信（可以伪造，也可能比真解压出来的小），
/// 所以按它拦一次之后，读的时候再按实际读到的字节拦一次。
pub(super) fn read(bytes: &[u8]) -> Result<Vec<ArchiveEntry>, ArchiveError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut entries = Vec::with_capacity(archive.len());
    let mut total: u64 = 0;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index)?;
        if file.is_dir() {
            continue;
        }
        let name = file.name().to_string();
        if file.size() > MAX_ENTRY_BYTES {
            return Err(ArchiveError::EntryTooLarge {
                name,
                size: file.size(),
                limit: MAX_ENTRY_BYTES,
            });
        }
        let mut buffer = Vec::with_capacity(file.size() as usize);
        (&mut file)
            .take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut buffer)?;
        if buffer.len() as u64 > MAX_ENTRY_BYTES {
            return Err(ArchiveError::EntryTooLarge {
                name,
                size: buffer.len() as u64,
                limit: MAX_ENTRY_BYTES,
            });
        }
        total += buffer.len() as u64;
        if total > MAX_TOTAL_BYTES {
            return Err(ArchiveError::TotalTooLarge {
                name,
                total,
                limit: MAX_TOTAL_BYTES,
            });
        }
        entries.push(ArchiveEntry {
            name,
            bytes: buffer,
            compressed: file.compression() != CompressionMethod::Stored,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<ArchiveEntry> {
        vec![
            ArchiveEntry {
                name: "manifest.json".to_string(),
                bytes: br#"{"format":1,"text":"doc.json"}"#.to_vec(),
                compressed: true,
            },
            ArchiveEntry {
                name: "doc.json".to_string(),
                bytes: "{\"id\":\"d1\",\"type\":\"doc\"}\n".as_bytes().to_vec(),
                compressed: true,
            },
            ArchiveEntry {
                name: "assets/00.png".to_string(),
                bytes: vec![0x89, 0x50, 0x4e, 0x47],
                compressed: false,
            },
        ]
    }

    #[test]
    fn the_same_entries_pack_into_the_same_bytes() {
        let first = write(&entries()).expect("打包到内存不会失败");
        let second = write(&entries()).expect("打包到内存不会失败");
        assert_eq!(first, second, "同样的条目应打出同样的包");
        assert!(first.starts_with(&[0x50, 0x4b]), "结果是一个 zip");
    }

    #[test]
    fn read_gives_back_the_entries_in_order() {
        let read_back =
            read(&write(&entries()).expect("打包到内存不会失败")).expect("刚打出来的包读得回来");
        assert_eq!(read_back, entries());
    }

    #[test]
    fn a_truncated_package_is_reported_not_misread() {
        let bytes = write(&entries()).expect("打包到内存不会失败");
        let cut = &bytes[..bytes.len() / 2];
        assert!(
            matches!(read(cut), Err(ArchiveError::Zip(_))),
            "截断的包应报错"
        );
    }

    /// 把第一个条目的「未压缩大小」改掉：ZipArchive 看的是中央目录里那一份，
    /// 伪造的头（或写坏的头）改这里，压缩数据本身还是合法的
    fn forge_declared_size(bytes: &mut [u8], size: u32) {
        let eocd = bytes
            .windows(4)
            .rposition(|window| window == [0x50, 0x4b, 0x05, 0x06])
            .expect("zip 末尾有中央目录结束记录");
        let central = u32::from_le_bytes(bytes[eocd + 16..eocd + 20].try_into().unwrap()) as usize;
        assert_eq!(
            &bytes[central..central + 4],
            [0x50, 0x4b, 0x01, 0x02],
            "中央目录文件头"
        );
        bytes[central + 24..central + 28].copy_from_slice(&size.to_le_bytes());
    }

    /// 头里声称超过单条上限的条目：不读内容就拒（不是读进来再判——那正是要防的）
    #[test]
    fn an_entry_declaring_more_than_the_limit_is_refused_before_reading_it() {
        let mut bytes = write(&entries()).expect("打包到内存不会失败");
        forge_declared_size(&mut bytes, (MAX_ENTRY_BYTES + 1) as u32);
        assert!(
            matches!(read(&bytes), Err(ArchiveError::EntryTooLarge { .. })),
            "头里声称 32 MiB 以上的条目应被拒"
        );
    }

    /// 头里写小了、解压出来才发现超上限的条目（压缩炸弹的形态）：按读到的字节拒；
    /// 不伪造头的同一份包按声明的大小拒
    #[test]
    fn an_entry_that_grows_past_the_limit_while_reading_is_refused() {
        let big = vec![0u8; MAX_ENTRY_BYTES as usize + 1];
        let bytes = write(&[ArchiveEntry {
            name: "assets/huge.bin".to_string(),
            bytes: big,
            compressed: true,
        }])
        .expect("打包到内存不会失败");
        let mut understated = bytes.clone();
        forge_declared_size(&mut understated, 1);
        assert!(
            matches!(read(&understated), Err(ArchiveError::EntryTooLarge { .. })),
            "头里写 1 字节、解压出来超过上限的条目应被拒"
        );
        assert!(
            matches!(read(&bytes), Err(ArchiveError::EntryTooLarge { .. })),
            "不伪造头的同一份包也按声明的大小拒"
        );
    }

    #[test]
    fn directory_entries_are_skipped() {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.add_directory("assets/", SimpleFileOptions::default())
            .expect("目录条目写进内存");
        zip.start_file("doc.json", SimpleFileOptions::default())
            .expect("条目写进内存");
        zip.write_all(b"x").expect("条目写进内存");
        let bytes = zip.finish().expect("打包到内存不会失败").into_inner();
        let names: Vec<String> = read(&bytes)
            .expect("刚打出来的包读得回来")
            .into_iter()
            .map(|entry| entry.name)
            .collect();
        assert_eq!(names, vec!["doc.json".to_string()]);
    }
}
