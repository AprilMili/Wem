//! 落盘不是内核的职责：内核只产出「这条结果太大」的事实，业务决定存哪、
//! 存不存。产品的实现住 wem-agent（会话数据目录的布局在那里）；内核自带一份
//! 内存实现给没有产品的调用方当默认值

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::model::vocabulary::ToolArtifactRef;

/// 存不了：原因如实带回，由调用方决定怎么留痕——落盘失败不把一次成功的
/// 工具调用变成错误，预览照发、只是没有全文路径
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ArtifactError(
    #[source]
    #[from]
    pub std::io::Error,
);

#[async_trait::async_trait]
pub trait ArtifactStore: Send + Sync {
    /// 结果太大，你决定存哪、存不存；给我一个能取回的引用
    async fn put_text(&self, content: &str) -> Result<ToolArtifactRef, ArtifactError>;

    /// 二进制产出（图片、资源 blob）：同一目录按扩展名存，返回路径
    async fn put_binary(&self, bytes: &[u8], extension: &str) -> Result<PathBuf, ArtifactError>;

    /// 图片快照：按内容哈希落进会话目录的 images/，同一份内容返回同一路径
    async fn put_image(&self, bytes: &[u8], extension: &str) -> Result<PathBuf, ArtifactError>;

    /// 这个路径是不是你存过的产物。读到自己写的产物就不再落一次盘——
    /// 再落只会让模型在产物之间循环
    fn is_artifact(&self, path: &Path) -> bool;
}

// ─── 内存实现 ──────────────────────────────────────────────────

/// 内存实现里的引用前缀：path 是取回的键，不是磁盘路径
const MEMORY_PREFIX: &str = "memory:";

/// 内存里的产物存储：不落盘的调用方（独立使用、测试）用。引用里的 path 是
/// 取回的键（memory:<id>.<ext>），只有本存储认得；读它的只有 text()
#[derive(Debug, Default)]
pub struct MemoryArtifactStore {
    files: Mutex<Vec<(PathBuf, Vec<u8>)>>,
}

impl MemoryArtifactStore {
    /// 按 put_text 交回的键取回正文（二进制产出按 Vec<u8> 存，这里按 UTF-8 读）
    pub fn text(&self, path: &Path) -> Option<String> {
        let files = self.files.lock().unwrap_or_else(|error| error.into_inner());
        files
            .iter()
            .find(|(key, _)| key == path)
            .map(|(_, bytes)| String::from_utf8_lossy(bytes).into_owned())
    }

    fn put(&self, extension: &str, bytes: Vec<u8>) -> PathBuf {
        let key = PathBuf::from(format!(
            "{MEMORY_PREFIX}{}.{extension}",
            uuid::Uuid::new_v4()
        ));
        self.files
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .push((key.clone(), bytes));
        key
    }
}

#[async_trait::async_trait]
impl ArtifactStore for MemoryArtifactStore {
    async fn put_text(&self, content: &str) -> Result<ToolArtifactRef, ArtifactError> {
        let original_bytes = content.len() as u64;
        let key = self.put("txt", content.as_bytes().to_vec());
        Ok(ToolArtifactRef {
            path: key.to_string_lossy().into_owned(),
            original_bytes,
        })
    }

    async fn put_binary(&self, bytes: &[u8], extension: &str) -> Result<PathBuf, ArtifactError> {
        Ok(self.put(extension, bytes.to_vec()))
    }

    async fn put_image(&self, bytes: &[u8], extension: &str) -> Result<PathBuf, ArtifactError> {
        let hash = blake3::hash(bytes).to_hex();
        let key = PathBuf::from(format!("{MEMORY_PREFIX}{hash}.{extension}"));
        let mut files = self.files.lock().unwrap_or_else(|error| error.into_inner());
        if !files.iter().any(|(existing, _)| existing == &key) {
            files.push((key.clone(), bytes.to_vec()));
        }
        Ok(key)
    }

    fn is_artifact(&self, path: &Path) -> bool {
        path.to_string_lossy().starts_with(MEMORY_PREFIX)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 存得进、取得回；自己发的键认得，别人的路径不认
    #[tokio::test]
    async fn text_round_trips_and_only_own_keys_count_as_artifacts() {
        let store = MemoryArtifactStore::default();
        let reference = store.put_text("全文").await.expect("内存存储不会失败");
        assert_eq!(reference.original_bytes, "全文".len() as u64);
        let key = Path::new(&reference.path);
        assert_eq!(store.text(key).as_deref(), Some("全文"));
        assert!(store.is_artifact(key), "自己发的键是产物");
        assert!(!store.is_artifact(Path::new("README.md")), "别的路径不是");
    }
}
