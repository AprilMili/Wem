//! 知识库用例的错误：这一层只说「要的东西不存在 / 参数不对 / 版本旧了 / 还没初始化 /
//! 这台机器出问题」，翻成哪个 JSON-RPC 错误码是接入层的事（api/error.rs）。

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub(crate) enum UseCaseError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    NotFound(String),
    /// 要改的文档在调用方读过之后被别人改过：点名文档 ID
    #[error("文档 {doc_id} 有了新版本")]
    VersionConflict { doc_id: String },
    /// 要存的单文件在调用方读过之后被别人改过：点名磁盘路径
    #[error("文件 {} 在你读过之后被改过", .path.display())]
    FileVersionConflict { path: PathBuf },
    #[error("{0}")]
    NotInitialized(String),
    #[error("{0}")]
    Internal(String),
}

impl From<wem_knowledge::workspace::MissingDocument> for UseCaseError {
    fn from(error: wem_knowledge::workspace::MissingDocument) -> Self {
        UseCaseError::NotFound(error.path.display().to_string())
    }
}

impl From<wem_knowledge::workspace::WorkspaceError> for UseCaseError {
    fn from(error: wem_knowledge::workspace::WorkspaceError) -> Self {
        use wem_knowledge::workspace::WorkspaceError as S;
        let text = error.to_string();
        match error {
            S::UnknownDoc(id) => UseCaseError::NotFound(id),
            S::Missing(missing) => missing.into(),
            S::UnknownAsset { asset_id, .. } => UseCaseError::NotFound(asset_id),
            S::Stale { doc_id } => UseCaseError::VersionConflict { doc_id },
            S::NotInitialized { .. } => UseCaseError::NotInitialized(text),
            S::BadFolder { .. }
            | S::FolderExists { .. }
            | S::FolderNotEmpty { .. }
            | S::NameTaken { .. } => UseCaseError::BadRequest(text),
            S::FolderIsRoot => UseCaseError::BadRequest(text),
            S::UnknownFolder(path) => UseCaseError::NotFound(path),
            S::Op { .. } => UseCaseError::BadRequest(text),
            // 收录被拒：这篇已经在知识库里，或者它的块 ID 和库里的文档撞了
            S::AlreadyCollected { .. } | S::BlockConflict(_) => UseCaseError::BadRequest(text),
            S::OpenRoot { .. } | S::NotAFolder { .. } => UseCaseError::BadRequest(text),
            S::Walk { .. } | S::Move { .. } | S::Package { .. } | S::Index(_) => {
                UseCaseError::Internal(text)
            }
            S::FolderCreate { .. } | S::FolderRemove { .. } => UseCaseError::Internal(text),
            // 建不了 .wem、写不了它的忽略规则、打不开它的索引库：都是这台机器的事
            S::CreateMeta { .. } | S::WriteIgnore { .. } | S::OpenIndex { .. } => {
                UseCaseError::Internal(text)
            }
        }
    }
}

impl From<wem_knowledge::standalone::StandaloneError> for UseCaseError {
    fn from(error: wem_knowledge::standalone::StandaloneError) -> Self {
        use wem_knowledge::standalone::StandaloneError as S;
        let text = error.to_string();
        match error {
            S::Missing(missing) => missing.into(),
            S::Stale { path } => UseCaseError::FileVersionConflict { path },
            S::Invalid { .. } | S::DifferentDoc { .. } => UseCaseError::BadRequest(text),
            S::Package { .. } => UseCaseError::Internal(text),
        }
    }
}

impl From<crate::knowledge::OpenError> for UseCaseError {
    fn from(error: crate::knowledge::OpenError) -> Self {
        match error {
            crate::knowledge::OpenError::Workspace { source, .. } => UseCaseError::from(*source),
            other => UseCaseError::Internal(other.to_string()),
        }
    }
}

impl From<wem_knowledge::index::IndexError> for UseCaseError {
    fn from(error: wem_knowledge::index::IndexError) -> Self {
        UseCaseError::Internal(error.to_string())
    }
}
