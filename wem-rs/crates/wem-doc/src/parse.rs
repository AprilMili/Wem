//! 从 wemd 的字节读出一篇文档：清单、正文、资源；认不出的部分原样留在文档里。
//!
//! 读是宽容的：清单上多出来的键、不是清单正文资源的条目、正文的空白与键序都读得下来，
//! 写回时原样出去。结构上的错（根不是 doc、块 ID 重复或为空、格式版本太新）由正文那一层
//! 报（见 body）——修不了的东西不能装作读懂了。

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::{Map, Value};

use crate::archive::{self, ArchiveEntry, ArchiveError};
use crate::asset::{ASSET_DIR, Asset, asset_of_entry_name};
use crate::body::{self, BodyError, without_bom};
use crate::document::{Document, Unrecognized};
use crate::manifest::{MANIFEST_ENTRY, Manifest};

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error(transparent)]
    Archive(#[from] ArchiveError),
    #[error(transparent)]
    Body(#[from] BodyError),
    #[error("包里没有清单")]
    MissingManifest,
    #[error("清单不是 UTF-8 文本")]
    ManifestNotUtf8,
    #[error("清单读不懂: {0}")]
    BadManifest(String),
    #[error("清单指明的正文条目 {0} 不在包里")]
    MissingText(String),
    #[error("正文条目 {0} 不是 UTF-8 文本")]
    TextNotUtf8(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

impl Document {
    /// 从 wemd 的字节读出一篇文档。
    pub fn from_bytes(bytes: &[u8]) -> Result<Document, ParseError> {
        let entries = archive::read(bytes)?;
        let manifest_bytes = lookup(&entries, MANIFEST_ENTRY).ok_or(ParseError::MissingManifest)?;
        let manifest_text =
            std::str::from_utf8(manifest_bytes).map_err(|_| ParseError::ManifestNotUtf8)?;
        let manifest = read_manifest(manifest_text)?;
        let text_entry = manifest.text.clone();
        let body_bytes = lookup(&entries, &text_entry)
            .ok_or_else(|| ParseError::MissingText(text_entry.clone()))?;
        let body_text = std::str::from_utf8(body_bytes)
            .map_err(|_| ParseError::TextNotUtf8(text_entry.clone()))?;

        let root = body::read(body_text)?;
        let mut assets = BTreeMap::new();
        let mut unknown_entries = Vec::new();
        for entry in entries {
            if entry.name == MANIFEST_ENTRY || entry.name == text_entry {
                continue;
            }
            match entry
                .name
                .strip_prefix(ASSET_DIR)
                .and_then(asset_of_entry_name)
            {
                // 包里一份内容一个条目；同一个 ID 的第二个条目（扩展名不同）认不出该是哪一个，
                // 当认不出的条目原样留着，写回时一个都不丢
                Some((id, extension)) if !assets.contains_key(&id) => {
                    assets.insert(
                        id,
                        Asset {
                            extension,
                            bytes: entry.bytes,
                        },
                    );
                }
                _ => unknown_entries.push(entry),
            }
        }
        let mut document = Document::new(
            root.id,
            root.title,
            root.props,
            root.children,
            assets,
            Unrecognized {
                manifest_keys: manifest.unknown,
                entries: unknown_entries,
            },
        );
        document.format = root.format;
        Ok(document)
    }

    pub fn open(path: &Path) -> Result<Document, ParseError> {
        Self::from_bytes(&std::fs::read(path)?)
    }
}

fn lookup<'a>(entries: &'a [ArchiveEntry], name: &str) -> Option<&'a [u8]> {
    entries
        .iter()
        .find(|entry| entry.name == name)
        .map(|entry| entry.bytes.as_slice())
}

/// 读一行清单。认不出的键进 unknown，写回时带回去。
fn read_manifest(text: &str) -> Result<Manifest, ParseError> {
    let mut object: Map<String, Value> = match serde_json::from_str(without_bom(text)) {
        Ok(Value::Object(object)) => object,
        Ok(_) => return Err(ParseError::BadManifest("清单不是一个对象".to_string())),
        Err(error) => return Err(ParseError::BadManifest(error.to_string())),
    };
    // 格式版本原来写在清单上，现在在正文根上。老包的清单带着它，读到就丢：留着会被当成
    // 认不出的键写回去，和正文根上的版本对不上。
    object.remove("format");
    let text = match object.remove("text") {
        Some(Value::String(text)) => text,
        _ => return Err(ParseError::BadManifest("清单里没有 \"text\"".to_string())),
    };
    Ok(Manifest {
        text,
        unknown: object,
    })
}
