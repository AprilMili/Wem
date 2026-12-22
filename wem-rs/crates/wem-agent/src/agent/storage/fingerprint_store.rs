//! 指纹的持久化 — 调用方给的根目录下的 file_tracker.json
//!
//! 内核的 FileReadTracker 只产出整份指纹（FingerprintStore）；存哪、什么格式
//! 在这里。文件名与形状是既有布局：重启后的 daemon 读回同一份，
//! 「自己编辑过的文件自己应该知道」跨重启成立。根目录从哪来由调用方传

use std::path::{Path, PathBuf};

use crate::agent::storage::file_tracker::{FingerprintStore, TrackedFile};
use crate::agent::storage::write_atomic;
use serde::{Deserialize, Serialize};

/// file_tracker.json 的文件名（根目录下）
const FILE_NAME: &str = "file_tracker.json";

/// 内容哈希的算法标记。哈希换了算法，旧指纹一律作废：那批数字是旧算法算的，
/// 读回来必然对不上内容（会到处报「被外部改过」）。不清空就只有一种补救——
/// 做迁移；但指纹只是「省一次重读」，重读一次就够了，不值得为它留兼容代码
const HASH_ALGORITHM: &str = "blake3";

pub struct FileFingerprintStore {
    path: PathBuf,
}

impl FileFingerprintStore {
    /// 根目录下的默认位置：产品传数据根，测试传自己的临时目录
    pub fn at(root: &Path) -> Self {
        Self {
            path: root.join(FILE_NAME),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl FingerprintStore for FileFingerprintStore {
    /// 读回上次留下的指纹。文件不存在、坏了、算法标记不是当前的，都按「没有
    /// 存过」处理——指纹只是省一次重读，读不回来最多让模型多读一次文件，不该
    /// 挡住启动；但后两种要留痕，否则重启后满屏「未读过」无从排查
    fn load(&self) -> Vec<TrackedFile> {
        let Some(bytes) = std::fs::read(&self.path).ok() else {
            return Vec::new();
        };
        match serde_json::from_slice::<StoreFile>(&bytes) {
            Ok(file) if file.hash == HASH_ALGORITHM => file
                .entries
                .into_iter()
                .map(FingerprintEntry::into_tracked)
                .collect(),
            Ok(file) => {
                tracing::debug!(
                    path = %self.path.display(),
                    hash = %file.hash,
                    "file_tracker.json 是别的哈希算法算的，整份作废"
                );
                Vec::new()
            }
            Err(error) => {
                tracing::debug!(
                    path = %self.path.display(),
                    %error,
                    "file_tracker.json 坏了，按没有存过处理"
                );
                Vec::new()
            }
        }
    }

    /// 整份替换写穿（原子写：断电时要么整份旧的要么整份新的）。失败只留痕：
    /// 持久化失败不能反过来挡编辑
    fn save(&self, files: &[TrackedFile]) {
        let file = StoreFile {
            hash: HASH_ALGORITHM.to_string(),
            entries: files.iter().map(FingerprintEntry::from_tracked).collect(),
        };
        match serde_json::to_vec(&file) {
            Ok(bytes) => {
                if let Err(error) = write_atomic(&self.path, &bytes) {
                    tracing::debug!(path = %self.path.display(), %error, "file_tracker 持久化失败");
                }
            }
            Err(error) => {
                tracing::debug!(path = %self.path.display(), %error, "file_tracker 序列化失败")
            }
        }
    }
}

/// 文件里的条目形状（字段名是对旧数据的承诺，不改）
#[derive(Serialize, Deserialize)]
struct StoreFile {
    /// 算这些指纹用的算法（见 HASH_ALGORITHM）
    hash: String,
    entries: Vec<FingerprintEntry>,
}

#[derive(Serialize, Deserialize)]
struct FingerprintEntry {
    agent: String,
    path: PathBuf,
    hash: u64,
    size: u64,
}

impl FingerprintEntry {
    fn from_tracked(file: &TrackedFile) -> Self {
        Self {
            agent: file.agent.clone(),
            path: file.path.clone(),
            hash: file.hash,
            size: file.size,
        }
    }

    fn into_tracked(self) -> TrackedFile {
        TrackedFile {
            agent: self.agent,
            path: self.path,
            hash: self.hash,
            size: self.size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::storage::file_tracker::{FileReadTracker, ReadTracker};
    use std::sync::Arc;

    /// 文件形状（跨重启的承诺）：带算法标记 + 条目数组；目录里不留临时文件
    #[test]
    fn writes_the_legacy_json_shape() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let store = FileFingerprintStore::at(dir.path());
        store.save(&[TrackedFile {
            agent: "main".into(),
            path: PathBuf::from("l:/work/a.rs"),
            hash: 7,
            size: 42,
        }]);
        assert_eq!(
            std::fs::read_to_string(store.path()).unwrap(),
            r#"{"hash":"blake3","entries":[{"agent":"main","path":"l:/work/a.rs","hash":7,"size":42}]}"#
        );
        assert_eq!(store.load().len(), 1);
        let mut names = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        names.sort();
        assert_eq!(names, ["file_tracker.json"], "原子写不许留临时文件");
    }

    /// 旧算法的指纹（数组形状、没有标记）读回来当「没有存过」：哈希换了算法，
    /// 那些值已经不代表内容，宁可让模型重读一次文件
    #[test]
    fn fingerprints_from_another_algorithm_are_dropped() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let store = FileFingerprintStore::at(dir.path());

        std::fs::write(
            store.path(),
            r#"[{"agent":"main","path":"l:/work/a.rs","hash":7,"size":42}]"#,
        )
        .unwrap();
        assert!(store.load().is_empty(), "旧形状（无算法标记）当空");

        std::fs::write(
            store.path(),
            r#"{"hash":"default-hasher","entries":[{"agent":"main","path":"l:/work/a.rs","hash":7,"size":42}]}"#,
        )
        .unwrap();
        assert!(store.load().is_empty(), "旧算法的标记同样当空");
    }

    /// 读不回来按「没有存过」：文件不存在、内容坏了都不报错
    #[test]
    fn missing_or_broken_file_loads_nothing() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let store = FileFingerprintStore::at(dir.path());
        assert!(store.load().is_empty());
        std::fs::write(store.path(), "not json").unwrap();
        assert!(store.load().is_empty());
    }

    /// 跨重启往返：第一个实例的指纹经文件交给第二个实例，verify 仍放行
    #[test]
    fn fingerprints_survive_a_restart_through_the_file() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let store = Arc::new(FileFingerprintStore::at(dir.path()));
        let cwd = Path::new("/work");
        let path = PathBuf::from("a.rs");

        let first = FileReadTracker::persistent(store.clone());
        first.touch("main", &path, cwd, 10, 100);
        drop(first);

        let second = FileReadTracker::persistent(store);
        assert!(second.verify("main", &path, cwd, 10, 100).is_ok());
        assert!(second.verify("main", &path, cwd, 12, 200).is_err());
    }
}
