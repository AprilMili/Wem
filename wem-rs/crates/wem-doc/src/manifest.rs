//! 清单：包里指明正文条目名的地方。
//!
//! 清单只有一样，写出来永远是一行。别的工具写进来的键收在 unknown 里，写回时原样带回。
//! 文档的格式版本不在这里，在正文根上（见 body）：清单只是包的目录，正文才是文档。

use serde_json::{Map, Value};

pub(super) const MANIFEST_ENTRY: &str = "manifest.json";

/// 新包用这个名字；老包的清单里写的是哪个条目，就读哪个。
pub(super) const TEXT_ENTRY: &str = "doc.json";

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Manifest {
    pub(super) text: String,
    /// 认不出的键，写回时原样带回。
    pub(super) unknown: Map<String, Value>,
}

impl Manifest {
    /// 规范形式。text 在前，认不出的键按键名排在其后。
    pub(super) fn to_text(&self) -> String {
        let mut object = Map::new();
        object.insert("text".to_string(), Value::from(self.text.clone()));
        object.extend(self.unknown.clone());
        Value::Object(object).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_manifest_is_one_line_naming_the_text_entry() {
        let manifest = Manifest {
            text: TEXT_ENTRY.to_string(),
            unknown: Map::new(),
        };
        assert_eq!(
            manifest.to_text(),
            r#"{"text":"doc.json"}"#,
            "现有包里的清单就是这个字节串"
        );
    }

    #[test]
    fn keys_written_by_other_tools_are_carried_along() {
        let manifest = Manifest {
            text: TEXT_ENTRY.to_string(),
            unknown: Map::from_iter([("x-tool".to_string(), Value::from("v0"))]),
        };
        assert_eq!(manifest.to_text(), r#"{"text":"doc.json","x-tool":"v0"}"#);
    }
}
