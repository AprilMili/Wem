//! 附件：包里的一份资源，文件名是它的内容哈希加扩展名。

/// 资源在包里的目录。
pub(super) const ASSET_DIR: &str = "assets/";

/// 资源的 ID：内容 SHA-256 的前 128 位，32 个小写十六进制字符。
///
/// 这里只认形状，不重算哈希：算哈希要用 sha2，wem-doc 的依赖清单里没有它，校验由放
/// 资源进来的那一方做。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AssetId(String);

impl AssetId {
    /// 从 32 个小写十六进制字符读回来。别的一概不认。
    pub fn from_hex(text: &str) -> Option<Self> {
        let is_hex = |byte: u8| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte);
        (text.len() == 32 && text.bytes().all(is_hex)).then(|| Self(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// 条目名：assets/<id>.<扩展名>
    pub fn entry_name(&self, extension: &str) -> String {
        format!("{ASSET_DIR}{}.{extension}", self.0)
    }
}

/// 一份资源的内容和扩展名。条目名由两者定出来。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub extension: String,
    pub bytes: Vec<u8>,
}

/// 从条目名取出资源 ID 和扩展名。传入的名字不带 assets/ 前缀。
pub(super) fn asset_of_entry_name(name: &str) -> Option<(AssetId, String)> {
    let (id, extension) = name.split_once('.')?;
    if extension.is_empty() || !extension.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    Some((AssetId::from_hex(id)?, extension.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_asset_id_is_32_lowercase_hex_characters() {
        let id = AssetId::from_hex("9f2c7b04d1e6a3c85b0f7d2e4a69c1b3").expect("合法的 ID");
        assert_eq!(
            id.entry_name("png"),
            "assets/9f2c7b04d1e6a3c85b0f7d2e4a69c1b3.png"
        );
        assert_eq!(id.as_str(), "9f2c7b04d1e6a3c85b0f7d2e4a69c1b3");
        assert_eq!(AssetId::from_hex("00"), None, "长度不对");
        assert_eq!(
            AssetId::from_hex("9F2C7B04D1E6A3C85B0F7D2E4A69C1B3"),
            None,
            "只认小写"
        );
        assert_eq!(
            asset_of_entry_name("readme.txt"),
            None,
            "不是资源 ID 的名字不认"
        );
        assert_eq!(
            asset_of_entry_name(&format!("{}.png", "a".repeat(32))),
            Some((
                AssetId::from_hex(&"a".repeat(32)).expect("合法的 ID"),
                "png".to_string()
            ))
        );
    }
}
