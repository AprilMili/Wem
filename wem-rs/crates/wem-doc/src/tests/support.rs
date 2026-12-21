//! 单元测试公用的构造：把一段正文包成 wemd 的字节，造一份长的正文。

use serde_json::Map;

use crate::archive::{self, ArchiveEntry};
use crate::document::Document;
use crate::manifest::{MANIFEST_ENTRY, Manifest, TEXT_ENTRY};

/// 一份嵌套的正文：一个列表套着两个列表项，其中一项还有更深的一层。
pub(crate) const NESTED: &str = concat!(
    "{\"id\":\"d1\",\"type\":\"doc\",\"title\":\"笔记\",\"children\":[\n",
    "  {\"id\":\"p0\",\"type\":\"paragraph\",\"content\":\"开头\"},\n",
    "  {\"id\":\"l1\",\"type\":\"list\",\"ordered\":false,\"children\":[\n",
    "    {\"id\":\"i1\",\"type\":\"list_item\",\"content\":\"一\"},\n",
    "    {\"id\":\"i2\",\"type\":\"list_item\",\"content\":\"二\",\"children\":[\n",
    "      {\"id\":\"p2\",\"type\":\"paragraph\",\"content\":\"更深\"}\n",
    "    ]}\n",
    "  ]},\n",
    "  {\"id\":\"p3\",\"type\":\"paragraph\",\"content\":\"结尾\"}\n",
    "]}\n",
);

/// 清单条目。
pub(crate) fn manifest_entry() -> ArchiveEntry {
    let manifest = Manifest {
        text: TEXT_ENTRY.to_string(),
        unknown: Map::new(),
    };
    ArchiveEntry {
        name: MANIFEST_ENTRY.to_string(),
        bytes: manifest.to_text().into_bytes(),
        compressed: true,
    }
}

/// 正文条目。
pub(crate) fn text_entry(body: &str) -> ArchiveEntry {
    ArchiveEntry {
        name: TEXT_ENTRY.to_string(),
        bytes: body.as_bytes().to_vec(),
        compressed: true,
    }
}

/// 用给定的条目打一个包。测试里的条目都在内存里，打包不会失败。
pub(crate) fn pack(entries: &[ArchiveEntry]) -> Vec<u8> {
    archive::write(entries).expect("打包到内存不会失败")
}

/// 一段正文包成正常的包。
pub(crate) fn package(body: &str) -> Vec<u8> {
    pack(&[manifest_entry(), text_entry(body)])
}

/// 一段正文读出来的文档。
pub(crate) fn document(body: &str) -> Document {
    Document::from_bytes(&package(body)).expect("测试里的正文和清单都是合法的")
}
