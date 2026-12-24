//! 文件事实的约定：工具贴在工具结果块上的 file.seen 标签长什么样、版本怎么算、路径怎么归一。
//!
//! 模型「看过」一个文件，唯一的事实来源是有效上下文里工具结果块的 file.seen 标签：
//! read_file 读完整功贴，write_file / apply_patch 写完整功贴——写结果本身就是证据，
//! 不另记一张表。标签随消息落盘、重放、折叠：摘要顶替了那条消息，事实就消失，
//! 模型得重读。
//!
//! data（Seen）三段：version 是那一刻整份文件的 content_version；ranges 是这次
//! 看到的行区间（1-based、含端点；None = 整文件）；exists 说文件在不在（删过是
//! false，version 为空）。落盘产物的续读按字符区间记成另一个种类 artifact.seen：
//! 字符与行不是一个单位，不混。
//!
//! 版本是 blake3 全摘要的十六进制串：算法跨 Rust 版本稳定，值要进协议当版本号
//!（fs.read 的 baseVersion 与 fs.write 的 expected_version 也用它）。
//! 不能用 DefaultHasher：它的算法不保证跨 Rust 版本稳定。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wem_agent_core::model::vocabulary::Tag;

/// file.seen / artifact.seen 的 data
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Seen {
    pub version: String,
    pub ranges: Option<Vec<[usize; 2]>>,
    pub exists: bool,
}

impl Seen {
    /// 整文件都看过：整文件写、新建（图片不贴 file.seen）
    pub(crate) fn whole(version: impl Into<String>) -> Self {
        Self {
            version: version.into(),
            ranges: None,
            exists: true,
        }
    }

    /// 看到了几段区间（file.seen 是行，artifact.seen 是字符）
    pub(crate) fn ranged(version: impl Into<String>, ranges: Vec<[usize; 2]>) -> Self {
        Self {
            version: version.into(),
            ranges: Some(ranges),
            exists: true,
        }
    }

    /// 删掉了：文件不在，没有版本
    pub(crate) fn deleted() -> Self {
        Self {
            version: String::new(),
            ranges: None,
            exists: false,
        }
    }

    /// 贴成标签：key 是归一化路径
    pub(crate) fn tag(&self, kind: &str, path: &Path, working_dir: &Path) -> Tag {
        // Seen 的字段只有字符串、数字与布尔，序列化不会失败；真失败了当场停下，
        // 而不是贴一条空事实到账上
        let data = serde_json::to_value(self).expect("Seen 必然可序列化");
        Tag::new(kind, path_key(path, working_dir), data)
    }
}

/// 内容版本：blake3 全摘要的十六进制串
pub(crate) fn content_version(bytes: &[u8]) -> String {
    let mut hasher = VersionHasher::new();
    hasher.update(bytes);
    hasher.finish()
}

/// 流式算内容版本：调用方只留文件开头一段给客户端时，版本仍是完整字节的哈希——
/// 边读边喂，不把整份文件读进内存
pub(crate) struct VersionHasher(blake3::Hasher);

impl VersionHasher {
    pub(crate) fn new() -> Self {
        Self(blake3::Hasher::new())
    }

    pub(crate) fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    pub(crate) fn finish(self) -> String {
        self.0.finalize().to_hex().to_string()
    }
}

/// 归一化路径：同一文件的不同写法落成同一个 key。
///
/// - 相对路径按会话工作目录补全（模型两种写法都可能给出）
/// - 分隔符统一为 '/'，折叠重复分隔符，去掉末尾分隔符
/// - Windows 大小写不敏感：整体小写化（盘符与目录都按小写比）
///
/// 历史数据里 16 次「读过却报未读」正是路径写法差异造成的（L:/a/b、L:\a\b、相对）
pub(crate) fn path_key(path: &Path, working_dir: &Path) -> String {
    let absolute: PathBuf = if path.is_absolute() {
        path.to_path_buf()
    } else {
        working_dir.join(path)
    };
    let mut text = absolute.to_string_lossy().replace('\\', "/");
    while text.contains("//") {
        text = text.replace("//", "/");
    }
    let text = text.trim_end_matches('/');
    if cfg!(windows) {
        text.to_lowercase()
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wem_agent_core::model::vocabulary::FILE_SEEN;

    /// 版本要稳定、要分得开内容：它进协议当版本号，所以「跨版本换算法」等于换协议
    #[test]
    fn content_version_is_stable_and_tells_content_apart() {
        assert_eq!(content_version(b"hello"), content_version(b"hello"));
        assert_ne!(content_version(b"hello"), content_version(b"hellp"));
        assert_eq!(
            content_version(b"hello").len(),
            64,
            "blake3 全摘要的十六进制"
        );
        // 流式与一次算同一个值
        let mut hasher = VersionHasher::new();
        hasher.update(b"hel");
        hasher.update(b"lo");
        assert_eq!(hasher.finish(), content_version(b"hello"));
    }

    /// 同一文件的不同写法必须落成同一个 key：分隔符、大小写、相对/绝对
    #[test]
    fn path_key_normalizes_spelling() {
        let cwd = Path::new("L:\\CCSpace\\Wem");
        let a = path_key(Path::new("L:\\CCSpace\\Wem\\src\\main.rs"), cwd);
        let b = path_key(Path::new("L:/CCSpace/Wem/src/main.rs"), cwd);
        let c = path_key(Path::new("src/main.rs"), cwd);
        assert_eq!(a, b, "分隔符方向不应影响 key");
        assert_eq!(a, c, "相对与绝对路径应归一");
        if cfg!(windows) {
            let upper = path_key(Path::new("L:\\CCSPACE\\Wem\\SRC\\MAIN.RS"), cwd);
            assert_eq!(a, upper, "Windows 大小写不敏感");
        }
    }

    /// data 的落盘形状：三个字段平铺，ranges 的 null 与区间数组都读得回来
    #[test]
    fn seen_roundtrips_through_its_data_shape() {
        let cwd = Path::new("/work");
        let whole = Seen::whole("v1").tag(FILE_SEEN, Path::new("/work/a.rs"), cwd);
        assert_eq!(
            serde_json::to_value(&whole).unwrap(),
            serde_json::json!({
                "kind": "file.seen",
                "key": "/work/a.rs",
                "data": { "version": "v1", "ranges": null, "exists": true }
            })
        );
        let ranged =
            Seen::ranged("v2", vec![[3, 7], [10, 12]]).tag(FILE_SEEN, Path::new("b.rs"), cwd);
        let back: Seen = serde_json::from_value(ranged.data.clone()).unwrap();
        assert_eq!(back.ranges, Some(vec![[3, 7], [10, 12]]));
        assert_eq!(
            serde_json::to_value(&ranged).unwrap()["data"]["ranges"],
            serde_json::json!([[3, 7], [10, 12]])
        );
        assert!(!Seen::deleted().exists);
    }
}
