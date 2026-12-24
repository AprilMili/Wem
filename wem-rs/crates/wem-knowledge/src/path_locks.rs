//! 按规范路径分的进程内互斥。
//!
//! 单文件保存与知识库收录会碰同一个源文件：保存写临时文件再改名，收录拷走向它
//! 落位并删源。两边拿同一把按路径的锁，才不会出现「收了 v1、删源时把刚保存的 v2
//! 一起删掉」。只管本进程；别的编辑器、另一个 daemon 既拿不到这把锁，也不改写它
//! 维护的共享状态。

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// 规范路径 → 那把锁。表里只留 Weak：没有使用者的路径不占表项，下一次加锁时
/// 新建；正在用或正等着的调用方各持一个 Arc，锁一直活到最后一个放手。
static LOCKS: OnceLock<Mutex<BTreeMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();

/// 同一个规范路径始终交回同一个锁。路径不存在（比如保存刚发现文件被移走）时
/// 退回「规范父目录 + 文件名」，仍能认出同一目录下的同一个名字。
pub(crate) fn lock_for(path: &Path) -> Arc<Mutex<()>> {
    let key = canonical_key(path);
    let table = LOCKS.get_or_init(|| Mutex::new(BTreeMap::new()));
    let mut locks = table
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(lock) = locks.get(&key).and_then(Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(Mutex::new(()));
    locks.insert(key, Arc::downgrade(&lock));
    lock
}

fn canonical_key(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    match (std::fs::canonicalize(parent), path.file_name()) {
        (Ok(parent), Some(name)) => parent.join(name),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_uses_the_same_lock_until_every_holder_releases_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wemd");
        std::fs::write(&path, b"x").unwrap();
        let alias = dir.path().join(".").join("a.wemd");

        let first = lock_for(&path);
        let second = lock_for(&alias);
        assert!(Arc::ptr_eq(&first, &second), "同一文件的两种写法同锁");
        drop(first);
        drop(second);

        // 没有持有者之后表里是空 Weak，再取是一把新锁
        let fresh = lock_for(&path);
        assert_eq!(Arc::strong_count(&fresh), 1);
    }
}
