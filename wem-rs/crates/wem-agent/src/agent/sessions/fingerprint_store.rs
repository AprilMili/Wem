//! 指纹的持久化 — 数据根下的 file_tracker.json
//!
//! 内核的 FileReadTracker 只产出整份指纹（FingerprintStore）；存哪、什么格式
//! 在这里。文件名与形状是既有布局：重启后的 daemon 读回同一份，
//! 「自己编辑过的文件自己应该知道」跨重启成立

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use wem_agent_core::agent::tools::file_tracker::{FingerprintStore, TrackedFile};

/// file_tracker.json 的文件名（数据根下）
const FILE_NAME: &str = "file_tracker.json";

/// 内容哈希的算法标记。哈希换了算法，旧指纹一律作废：那批数字是旧算法算的，
/// 读回来必然对不上内容（会到处报「被外部改过」）。不清空就只有一种补救——
/// 做迁移；但指纹只是「省一次重读」，重读一次就够了，不值得为它留兼容代码
const HASH_ALGORITHM: &str = "blake3";

pub struct FileFingerprintStore {
    path: PathBuf,
}

impl FileFingerprintStore {
    /// 数据根下的默认位置（daemon 启动时装一次）
    pub fn at_data_root() -> Self {
        Self {
            path: wem_layout::data_root().join(FILE_NAME),
        }
    }

    /// 指定位置（测试用）
    pub fn at(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl FingerprintStore for FileFingerprintStore {
    /// 读回上次留下的指纹；文件不存在或坏了都按「没有存过」处理——
    /// 指纹只是省一次重读，读不回来最多让模型多读一次文件，不该挡住启动
    fn load(&self) -> Vec<TrackedFile> {
        std::fs::read(&self.path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<StoreFile>(&bytes).ok())
            // 没有标记、或标记不是当前算法的，一律当「没有存过」
            .filter(|file| file.hash == HASH_ALGORITHM)
            .map(|file| {
                file.entries
                    .into_iter()
                    .map(FingerprintEntry::into_tracked)
                    .collect()
            })
            .unwrap_or_default()
    }

    /// 整份替换写穿。失败只留痕：持久化失败不能反过来挡编辑
    fn save(&self, files: &[TrackedFile]) {
        let entries: Vec<FingerprintEntry> =
            files.iter().map(FingerprintEntry::from_tracked).collect();
        let file = StoreFile {
            hash: HASH_ALGORITHM.to_string(),
            entries,
        };
        match serde_json::to_vec(&file) {
            Ok(bytes) => {
                if let Err(e) = std::fs::write(&self.path, bytes) {
                    tracing::debug!("file_tracker 持久化失败: {e}");
                }
            }
            Err(e) => tracing::debug!("file_tracker 序列化失败: {e}"),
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
    use std::sync::Arc;
    use wem_agent_core::agent::tools::file_tracker::FileReadTracker;

    /// 文件形状（跨重启的承诺）：带算法标记 + 条目数组；标记不在就整份作废
    #[test]
    fn writes_the_legacy_json_shape() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let store = FileFingerprintStore::at(dir.path().join("file_tracker.json"));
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
    }

    /// 旧算法的指纹（数组形状、没有标记）读回来当「没有存过」：哈希换了算法，
    /// 那些值已经不代表内容，宁可让模型重读一次文件
    #[test]
    fn fingerprints_from_another_algorithm_are_dropped() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let store = FileFingerprintStore::at(dir.path().join("file_tracker.json"));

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
        let store = FileFingerprintStore::at(dir.path().join("file_tracker.json"));
        assert!(store.load().is_empty());
        std::fs::write(store.path(), "not json").unwrap();
        assert!(store.load().is_empty());
    }

    /// 跨重启往返：第一个实例的指纹经文件交给第二个实例，verify 仍放行
    #[test]
    fn fingerprints_survive_a_restart_through_the_file() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let store = Arc::new(FileFingerprintStore::at(
            dir.path().join("file_tracker.json"),
        ));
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
