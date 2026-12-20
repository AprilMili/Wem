//! FileArtifactStore — 工具产物的会话数据目录布局
//!
//! 内核只产出「这条结果太大」的事实，这里决定存哪：
//! `<sessions_root>/<owner>/tools/<uuid>.txt|.<ext>`。落盘与「这条路径是不是
//! 落盘内容」共用这一处布局；sessions_root 由调用方传，这里不认识数据根

use std::path::{Path, PathBuf};

use wem_agent_core::agent::tools::{ArtifactError, ArtifactStore};
use wem_agent_core::model::vocabulary::ToolArtifactRef;

pub struct FileArtifactStore {
    tools_dir: PathBuf,
}

impl FileArtifactStore {
    /// owner 是目录名：产品传会话 id，独立使用传自己的名字
    pub fn new(sessions_root: &Path, owner: &str) -> Self {
        Self {
            tools_dir: sessions_root.join(owner).join("tools"),
        }
    }

    async fn spill_dir(&self) -> PathBuf {
        let _ = tokio::fs::create_dir_all(&self.tools_dir).await;
        self.tools_dir.clone()
    }
}

#[async_trait::async_trait]
impl ArtifactStore for FileArtifactStore {
    async fn put_text(&self, content: &str) -> Result<ToolArtifactRef, ArtifactError> {
        let dir = self.spill_dir().await;
        let path = dir.join(format!("{}.txt", uuid::Uuid::new_v4()));
        let original_bytes = content.len() as u64;
        tokio::fs::write(&path, content).await?;
        Ok(ToolArtifactRef {
            path: path.to_string_lossy().into_owned(),
            original_bytes,
        })
    }

    /// 二进制产出落盘：内容本身就是一坨字节的结果（MCP 资源的 blob 段、
    /// prompt 里的图片）走同一条路——文件进 owner 的工具目录，结果里只留路径
    async fn put_binary(&self, bytes: &[u8], extension: &str) -> Result<PathBuf, ArtifactError> {
        let dir = self.spill_dir().await;
        let path = dir.join(format!("{}.{extension}", uuid::Uuid::new_v4()));
        tokio::fs::write(&path, bytes).await?;
        Ok(path)
    }

    /// 字面比较，不做 canonicalize：模型拿到的就是我们写下的绝对路径，原样回传
    /// 即命中；判错的一侧代价很小（多存一份副本），不值得为每次 read_file 加一次
    /// 规范化的系统调用。
    fn is_artifact(&self, path: &Path) -> bool {
        path.starts_with(&self.tools_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 布局不变：产物落在 owner 目录的 tools/ 下，文件名是 uuid.txt，引用带回原文字节数
    #[tokio::test]
    async fn text_artifacts_live_under_the_owner_tools_dir() {
        let root = tempfile::tempdir().expect("系统临时目录不可用");
        let store = FileArtifactStore::new(root.path(), "session");

        let artifact = store.put_text("hello").await.unwrap();

        assert_eq!(artifact.original_bytes, 5);
        let path = PathBuf::from(&artifact.path);
        assert!(
            path.starts_with(root.path().join("session").join("tools")),
            "落在调用方给的根下"
        );
        assert_eq!(path.extension().unwrap(), "txt");
        assert_eq!(tokio::fs::read_to_string(&path).await.unwrap(), "hello");
    }

    /// 二进制产物按扩展名存；同一份字节写两遍得到两个文件，谁也不覆盖谁；
    /// 自己存的路径认得出是产物
    #[tokio::test]
    async fn binary_artifacts_never_reuse_a_path_and_are_recognized() {
        let root = tempfile::tempdir().expect("系统临时目录不可用");
        let store = FileArtifactStore::new(root.path(), "session");

        let first = store.put_binary(b"a", "bin").await.unwrap();
        let second = store.put_binary(b"b", "bin").await.unwrap();

        assert_ne!(first, second);
        assert_eq!(first.extension().unwrap(), "bin");
        assert!(store.is_artifact(&first));
        assert!(!store.is_artifact(Path::new("/elsewhere/bin")));
    }
}
