//! 行内 Markdown 里的 wem 地址：指向一篇文档、一个块或一份资源。
//!
//! 一条地址以词开头：wem://doc/<id>、wem://block/<id>、wem://asset/<id>。这个词、它指向的
//! 引用块类型、索引里记的引用种类一一对应，所以三种词只在这里写一份：建索引从这里认地址，
//! Markdown 导入导出从这里写回和认回。

use super::BlockType;

/// 一条 wem 地址指向什么。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Doc,
    Block,
    Asset,
}

impl LinkKind {
    /// 认一条 wem 地址：交回它指向什么的种类和目标的 ID。别的地址、空的或带斜杠的 ID 都不认。
    pub fn parse(url: &str) -> Option<(Self, &str)> {
        let rest = url.strip_prefix("wem://")?;
        let (scheme, target) = rest.split_once('/')?;
        let kind = match scheme {
            "doc" => Self::Doc,
            "block" => Self::Block,
            "asset" => Self::Asset,
            _ => return None,
        };
        (!target.is_empty() && !target.contains('/')).then_some((kind, target))
    }

    /// 这种地址在 Markdown 里怎么写。
    pub fn url(self, target: &str) -> String {
        let scheme = match self {
            Self::Doc => "doc",
            Self::Block => "block",
            Self::Asset => "asset",
        };
        format!("wem://{scheme}/{target}")
    }

    /// 指向它的引用块类型。
    pub fn block_type(self) -> BlockType {
        match self {
            Self::Doc => BlockType::DocumentRef,
            Self::Block => BlockType::Embed,
            Self::Asset => BlockType::File,
        }
    }

    /// 引用块类型指向的东西写成哪种地址。图片、音视频和嵌入网页不是 wem 地址，没有对应。
    pub fn of_block_type(block_type: BlockType) -> Option<Self> {
        Some(match block_type {
            BlockType::DocumentRef => Self::Doc,
            BlockType::Embed => Self::Block,
            BlockType::File => Self::Asset,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_names_what_it_points_at_and_round_trips() {
        for (kind, url) in [
            (LinkKind::Doc, "wem://doc/d1"),
            (LinkKind::Block, "wem://block/b1"),
            (
                LinkKind::Asset,
                "wem://asset/9f2c7b04d1e6a3c85b0f7d2e4a69c1b3",
            ),
        ] {
            let (found, target) = LinkKind::parse(url).expect("三种地址都认得");
            assert_eq!(found, kind);
            assert_eq!(kind.url(target), url, "{url} 写回去还是它");
        }
    }

    #[test]
    fn anything_that_is_not_one_of_the_three_addresses_is_refused() {
        for url in [
            "https://example.com",
            "wem://doc/",
            "wem://doc/a/b",
            "wem://nope/a",
            "wem:doc/a",
            "doc/a",
        ] {
            assert_eq!(LinkKind::parse(url), None, "{url} 不是一条 wem 地址");
        }
    }

    #[test]
    fn each_kind_is_the_reference_block_that_points_at_it() {
        for (kind, block_type) in [
            (LinkKind::Doc, BlockType::DocumentRef),
            (LinkKind::Block, BlockType::Embed),
            (LinkKind::Asset, BlockType::File),
        ] {
            assert_eq!(kind.block_type(), block_type);
            assert_eq!(LinkKind::of_block_type(block_type), Some(kind));
        }
        for block_type in [BlockType::Image, BlockType::Audio, BlockType::Iframe] {
            assert_eq!(
                LinkKind::of_block_type(block_type),
                None,
                "{block_type:?} 不是 wem 地址"
            );
        }
    }
}
