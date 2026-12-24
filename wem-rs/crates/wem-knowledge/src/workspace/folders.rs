//! 文件夹：知识库里的真实目录。新建、删空目录，以及文档树要列的全部目录。
//!
//! 文件夹就是磁盘上的目录：除了文档包，用户放进去的任何文件都在这里。索引不记文件夹：
//! 列出文件夹靠读目录，扫描不为空目录建行。

use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::wemd::EXTENSION;

use super::WorkspaceError;
use super::naming::folder_path;
use super::scan::relative_string;
use super::workspace::Workspace;

impl Workspace {
    /// 在工作空间根下建一个文件夹，多级路径的父目录一起建出来。
    ///
    /// 目标已经是一个目录时拒绝；目标的位置上是一个文件、或者路径上有一段是文件，也拒绝。
    pub fn create_folder(&self, path: &str) -> Result<(), WorkspaceError> {
        let (relative, text) = self.folder_target(path)?;
        let absolute = self.root.join(&relative);
        if absolute.is_dir() {
            return Err(WorkspaceError::FolderExists { path: text });
        }
        if absolute.exists() {
            return Err(WorkspaceError::BadFolder {
                folder: path.to_string(),
                reason: "同名的位置已经有一个文件",
            });
        }
        for ancestor in absolute.ancestors().skip(1) {
            if ancestor == self.root {
                break;
            }
            if ancestor.is_file() {
                return Err(WorkspaceError::BadFolder {
                    folder: path.to_string(),
                    reason: "路径上有一段是文件，不是文件夹",
                });
            }
        }
        std::fs::create_dir_all(&absolute)
            .map_err(|source| WorkspaceError::FolderCreate { path: text, source })
    }

    /// 删一个空文件夹：里面不能有文件，也不能有子目录。点开头的文件同样算内容。
    ///
    /// 非空时报出里面有什么，目录不动；不存在时按找不到报。
    pub fn delete_folder(&self, path: &str) -> Result<(), WorkspaceError> {
        let (relative, text) = self.folder_target(path)?;
        let absolute = self.root.join(&relative);
        let metadata = match std::fs::metadata(&absolute) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Err(WorkspaceError::UnknownFolder(text));
            }
            Err(source) => {
                return Err(WorkspaceError::Walk {
                    path: absolute,
                    source,
                });
            }
        };
        if !metadata.is_dir() {
            return Err(WorkspaceError::BadFolder {
                folder: path.to_string(),
                reason: "那里是一个文件，不是文件夹",
            });
        }
        let mut documents = 0usize;
        let mut files = 0usize;
        let mut subfolders = 0usize;
        let entries = std::fs::read_dir(&absolute).map_err(|source| WorkspaceError::Walk {
            path: absolute.clone(),
            source,
        })?;
        for entry in entries {
            let entry = entry.map_err(|source| WorkspaceError::Walk {
                path: absolute.clone(),
                source,
            })?;
            let kind = entry.file_type().map_err(|source| WorkspaceError::Walk {
                path: absolute.clone(),
                source,
            })?;
            if kind.is_dir() {
                subfolders += 1;
            } else if is_document(&entry.file_name()) {
                documents += 1;
            } else {
                files += 1;
            }
        }
        if documents + files + subfolders > 0 {
            return Err(WorkspaceError::FolderNotEmpty {
                path: text,
                contents: describe_contents(documents, files, subfolders),
            });
        }
        std::fs::remove_dir(&absolute)
            .map_err(|source| WorkspaceError::FolderRemove { path: text, source })
    }

    /// 工作空间根下全部文件夹的相对路径，斜杠分隔，按路径排。
    ///
    /// 含空目录；跳过点开头的目录，.wem 也在其中。
    pub fn folders(&self) -> Result<Vec<String>, WorkspaceError> {
        let mut found = Vec::new();
        let mut pending = vec![(self.root.clone(), PathBuf::new())];
        while let Some((dir, relative_dir)) = pending.pop() {
            let entries = std::fs::read_dir(&dir).map_err(|source| WorkspaceError::Walk {
                path: dir.clone(),
                source,
            })?;
            for entry in entries {
                let entry = entry.map_err(|source| WorkspaceError::Walk {
                    path: dir.clone(),
                    source,
                })?;
                let file_name = entry.file_name();
                let Some(name) = file_name.to_str() else {
                    // 文件名不是合法的 Unicode，扫描也跳过它
                    continue;
                };
                if name.starts_with('.') {
                    continue;
                }
                let kind = entry.file_type().map_err(|source| WorkspaceError::Walk {
                    path: dir.clone(),
                    source,
                })?;
                if kind.is_dir() {
                    let relative = relative_dir.join(name);
                    found.push(relative_string(&relative));
                    pending.push((dir.join(name), relative));
                }
            }
        }
        found.sort();
        Ok(found)
    }

    /// 把调用方给的文件夹路径换成相对路径和文本形态。
    ///
    /// 路径必须是工作空间里的相对路径且不是根；已有的路径段里若有符号链接指到根外，
    /// 也在这里拒绝。
    fn folder_target(&self, path: &str) -> Result<(PathBuf, String), WorkspaceError> {
        let relative = folder_path(path)?;
        if relative.as_os_str().is_empty() {
            return Err(WorkspaceError::FolderIsRoot);
        }
        let text = relative_string(&relative);
        let absolute = wem_layout::contained_path(&self.root, &relative).map_err(|_| {
            WorkspaceError::BadFolder {
                folder: path.to_string(),
                reason: "必须在工作空间里面",
            }
        })?;
        self.ensure_real_inside(path, &absolute)?;
        Ok((relative, text))
    }

    /// 词法上在根里不代表真实位置也在：已有路径段里的符号链接可能指到外面。
    /// 把最近一个已存在的路径段 canonicalize 之后再核对一次。
    fn ensure_real_inside(&self, path: &str, absolute: &Path) -> Result<(), WorkspaceError> {
        let mut probe = absolute.to_path_buf();
        while !probe.exists() {
            if !probe.pop() {
                return Ok(());
            }
        }
        let real = dunce::canonicalize(&probe).map_err(|source| WorkspaceError::Walk {
            path: probe,
            source,
        })?;
        if wem_layout::contained_path(&self.root, &real).is_err() {
            return Err(WorkspaceError::BadFolder {
                folder: path.to_string(),
                reason: "指到工作空间外面去了",
            });
        }
        Ok(())
    }
}

/// 这个文件是不是扫描会认的文档包：不以点开头，扩展名是 .wemd。
fn is_document(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        !name.starts_with('.')
            && Path::new(name)
                .extension()
                .is_some_and(|extension| extension == EXTENSION)
    })
}

/// 非空文件夹里有什么：文档、别的文件、子文件夹各几个，按这个顺序说。
fn describe_contents(documents: usize, files: usize, subfolders: usize) -> String {
    let mut parts = Vec::new();
    if documents > 0 {
        parts.push(format!("{documents} 篇文档"));
    }
    if files > 0 {
        parts.push(format!("{files} 个文件"));
    }
    if subfolders > 0 {
        parts.push(format!("{subfolders} 个子文件夹"));
    }
    parts.join("、")
}
