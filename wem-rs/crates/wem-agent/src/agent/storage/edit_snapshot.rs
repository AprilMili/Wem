//! EditSnapshot — 编辑快照（撤销的数据层）：端口与实现同住一册。
//!
//! 快照点 = 一轮（一次 run / 一个 AgentLoop 实例）编辑前的原文集合。
//! 存储：<sessions_root>/<session_id>/snapshots/<point>/
//!   manifest.json   { created_at, files: [{ path(绝对), stored, size }] }
//!   f0 / f1 / ...   原文按序号存（原文件名可能含非法字符或重名，序号最稳）
//!
//! apply_patch / write_file 持有端口 Arc（注册时注入），实现按 (scope_id, agent_id)
//! 记每个 agent 本轮的开点与已存文件；一轮收尾由记录器 close_point 关掉，下一轮
//! 的首次编辑重新开。会话目录从哪来由调用方传：这里不认识数据根的布局。
//!
//! 与消息历史的关系：快照是附属数据（与 tools/ 落盘同一生命周期），不写
//! 消息历史——恢复动作经 SystemNotice 写日志告知模型；会话销毁随数据目录清理。
//! 全部保留到会话销毁，不做中途淘汰（简单可预期；有真实磁盘压力再加）。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// 编辑快照的端口：工具只认这三个动作，存哪、存不存由实现定
pub(crate) trait EditSnapshotStore: Send + Sync {
    /// 开一个快照点（本轮该 agent 首次编辑时；已开则复用当前点）。
    /// None = 开不了，本轮编辑不存快照
    fn open_point(&self, scope_id: &str, agent_id: &str) -> Option<String>;

    /// 把一份原文存进当前点；同一点里同一文件只存一次由实现去重。
    /// 没有开着的点时静默跳过——快照是安全带，不能阻塞编辑本身
    fn save_file(&self, scope_id: &str, agent_id: &str, path: &Path) -> bool;

    /// 一轮收尾：关掉该 agent 在该会话的当前点，下一轮的首次编辑重新开
    fn close_point(&self, scope_id: &str, agent_id: &str);
}

pub struct SnapshotStore {
    root: PathBuf,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct SnapshotManifest {
    /// 快照点创建时刻（RPC 回给客户端排序用）
    pub created_at: String,
    pub files: Vec<SnapshotEntry>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct SnapshotEntry {
    /// 原文件绝对路径（恢复写回的目标）
    pub path: String,
    /// 存储文件名（f0/f1/…；序号规避非法字符与重名）
    pub stored: String,
    #[serde(rename = "size")]
    pub size_bytes: u64,
    #[serde(rename = "existed")]
    #[serde(default = "default_was_present")]
    pub was_present: bool,
}

fn default_was_present() -> bool {
    true
}

#[derive(serde::Serialize, serde::Deserialize, Clone)]
pub struct RestoreIntent {
    pub target_point: String,
    pub undo_point: String,
    pub target_seq: i64,
    pub before_seq: i64,
}

impl SnapshotStore {
    /// 一个会话的快照目录：sessions_root 由调用方给（产品传数据根下的 sessions/）
    pub fn new(sessions_root: &Path, session_id: &str) -> Self {
        Self {
            root: sessions_root.join(session_id).join("snapshots"),
        }
    }

    /// 开启新快照点（目录 + 初始 manifest），返回点 id。
    /// id = 毫秒时间戳 + 4 位短随机（可按时间排序、防同毫秒碰撞）
    pub fn open_point(&self) -> Option<String> {
        let millis = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?
            .as_millis();
        let id = format!(
            "{millis}-{}",
            &uuid::Uuid::new_v4().simple().to_string()[..4]
        );
        std::fs::create_dir_all(self.root.join(&id)).ok()?;
        match self.write_manifest(
            &id,
            &SnapshotManifest {
                created_at: crate::time::now_iso(),
                files: Vec::new(),
            },
        ) {
            Ok(()) => Some(id),
            Err(error) => {
                tracing::warn!(point = %id, %error, "快照 manifest 初始化失败");
                let _ = std::fs::remove_dir_all(self.root.join(&id));
                None
            }
        }
    }

    /// 保存一个文件的当前原文到点（返回是否成功；失败不阻塞编辑）
    pub fn save_file(&self, point: &str, path: &Path) -> bool {
        self.save_file_state(point, path).is_some()
    }

    /// 保存文件当前状态；缺失也是一种状态，恢复中断时要删掉新创建的文件。
    fn save_file_state(&self, point: &str, path: &Path) -> Option<bool> {
        let (content, was_present) = match std::fs::read(path) {
            Ok(content) => (content, true),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (Vec::new(), false),
            Err(_) => return None,
        };
        let mut manifest = self.read_manifest(point).unwrap_or(SnapshotManifest {
            created_at: crate::time::now_iso(),
            files: Vec::new(),
        });
        let stored = format!("f{}", manifest.files.len());
        if std::fs::write(self.root.join(point).join(&stored), &content).is_err() {
            return None;
        }
        manifest.files.push(SnapshotEntry {
            path: path.to_string_lossy().into_owned(),
            stored: stored.clone(),
            size_bytes: content.len() as u64,
            was_present,
        });
        match self.write_manifest(point, &manifest) {
            Ok(()) => Some(was_present),
            Err(error) => {
                tracing::warn!(%point, %error, "快照 manifest 写入失败");
                let _ = std::fs::remove_file(self.root.join(point).join(&stored));
                None
            }
        }
    }

    /// 点列表（按 id 倒序 = 时间倒序）；同时返回 manifest 供 UI 展示文件数
    pub fn list_points(&self) -> Vec<(String, SnapshotManifest)> {
        let Ok(entries) = std::fs::read_dir(&self.root) else {
            return Vec::new();
        };
        let mut out: Vec<(String, SnapshotManifest)> = entries
            .flatten()
            .filter(|e| e.path().is_dir())
            .filter_map(|e| {
                let id = e.file_name().to_string_lossy().into_owned();
                let m = self.read_manifest(&id)?;
                Some((id, m))
            })
            .collect();
        out.sort_by(|a, b| b.0.cmp(&a.0));
        out
    }

    /// 读某点保存的原文（恢复用）
    fn read_stored(&self, point: &str, entry: &SnapshotEntry) -> Option<Vec<u8>> {
        std::fs::read(self.root.join(point).join(&entry.stored)).ok()
    }

    /// 把点内文件写回原路径（覆盖写回）。返回恢复的文件数
    pub fn restore(&self, point: &str) -> Result<usize, String> {
        let manifest = self
            .read_manifest(point)
            .ok_or_else(|| format!("快照点不存在：{point}"))?;
        let mut restored = 0usize;
        for entry in &manifest.files {
            if !entry.was_present {
                match std::fs::remove_file(&entry.path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(format!("删除 {} 失败: {error}", entry.path)),
                }
                restored += 1;
                continue;
            }
            let Some(content) = self.read_stored(point, entry) else {
                return Err(format!("快照 {point} 缺少文件 {}", entry.stored));
            };
            // 目标目录可能已不在：重建
            if let Some(parent) = Path::new(&entry.path).parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("创建 {} 失败: {error}", parent.display()))?;
            }
            std::fs::write(&entry.path, content)
                .map_err(|error| format!("恢复 {} 失败: {error}", entry.path))?;
            restored += 1;
        }
        Ok(restored)
    }

    pub fn begin_restore(
        &self,
        target_point: &str,
        target_seq: i64,
        before_seq: i64,
    ) -> Result<(RestoreIntent, usize), String> {
        let target = self
            .read_manifest(target_point)
            .ok_or_else(|| format!("快照点不存在：{target_point}"))?;
        let Some(undo_point) = self.open_point() else {
            return Err("无法创建回退撤销点".to_string());
        };
        for entry in &target.files {
            self.save_file_state(&undo_point, Path::new(&entry.path));
        }
        let intent = RestoreIntent {
            target_point: target_point.to_string(),
            undo_point,
            target_seq,
            before_seq,
        };
        self.write_restore_intent(&intent)?;
        match self.restore(target_point) {
            Ok(count) => Ok((intent, count)),
            Err(error) => match self.rollback_restore_intent(&intent) {
                Ok(_) => {
                    self.finish_restore(&intent);
                    Err(error)
                }
                Err(rollback_error) => Err(format!("{error}; 回滚撤销点失败: {rollback_error}")),
            },
        }
    }

    pub fn pending_restore(&self) -> Result<Option<RestoreIntent>, String> {
        let text = match std::fs::read_to_string(self.restore_intent_path()) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(format!("读取恢复意向失败: {error}")),
        };
        serde_json::from_str(&text)
            .map(Some)
            .map_err(|error| format!("解析恢复意向失败: {error}"))
    }

    pub fn finish_restore(&self, _intent: &RestoreIntent) {
        if let Err(error) = std::fs::remove_file(self.restore_intent_path())
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "删除恢复意向失败；下次装载会按已提交事件重放");
        }
    }

    pub fn rollback_restore_intent(&self, intent: &RestoreIntent) -> Result<usize, String> {
        self.restore(&intent.undo_point)
    }

    pub fn recover_restore(&self, committed: bool) -> Result<usize, String> {
        let intent = self
            .pending_restore()?
            .ok_or_else(|| "恢复意向不存在".to_string())?;
        let point = if committed {
            intent.target_point.as_str()
        } else {
            intent.undo_point.as_str()
        };
        let count = self.restore(point)?;
        self.finish_restore(&intent);
        Ok(count)
    }

    fn manifest_path(&self, point: &str) -> PathBuf {
        self.root.join(point).join("manifest.json")
    }

    fn read_manifest(&self, point: &str) -> Option<SnapshotManifest> {
        let text = std::fs::read_to_string(self.manifest_path(point)).ok()?;
        serde_json::from_str(&text).ok()
    }

    fn write_manifest(&self, point: &str, manifest: &SnapshotManifest) -> Result<(), String> {
        let text = serde_json::to_string_pretty(manifest)
            .map_err(|error| format!("序列化快照 manifest 失败: {error}"))?;
        write_atomic(&self.manifest_path(point), text.as_bytes())
            .map_err(|error| format!("写入快照 manifest 失败: {error}"))
    }

    fn restore_intent_path(&self) -> PathBuf {
        self.root.join("restore-intent.json")
    }

    fn write_restore_intent(&self, intent: &RestoreIntent) -> Result<(), String> {
        let text = serde_json::to_string(intent)
            .map_err(|error| format!("序列化恢复意向失败: {error}"))?;
        std::fs::create_dir_all(&self.root)
            .map_err(|error| format!("创建快照目录失败: {error}"))?;
        write_atomic(&self.restore_intent_path(), text.as_bytes())
            .map_err(|error| format!("写入恢复意向失败: {error}"))
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    {
        use std::io::Write;
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// 全仓只有一份的快照出口：按 (scope, agent) 记本轮的开点与已存文件，落盘按
/// 会话目录布局（sessions_root 由调用方给）。一轮收尾由记录器 close_point 关掉，
/// 下一轮的首次编辑重新开。
///
/// 为什么只有一份：编辑工具在它上面开点，记录器在它上面关点——各 new 一份的话
/// 关点落在空表上，「一轮收尾关点」永远不会发生，同文件第二轮再改不重新快照
pub struct SharedSnapshots {
    /// None = 不落盘（测试与不持久化的独立使用）：开点只给个 id，存文件只记一笔
    sessions_root: Option<Arc<PathBuf>>,
    points: Mutex<
        std::collections::HashMap<(String, String), (String, std::collections::HashSet<String>)>,
    >,
}

impl SharedSnapshots {
    /// 落盘的一份：sessions_root 是数据根下的 sessions/，由调用方从布局取
    pub fn new(sessions_root: &Path) -> Self {
        Self {
            sessions_root: Some(Arc::new(sessions_root.to_path_buf())),
            points: Mutex::new(std::collections::HashMap::new()),
        }
    }

    /// 不落盘的一份：开点返回合成 id、存文件只记一笔、关点清账。
    /// 给测试与不持久化的独立使用；编辑工具的行为面（去重、关点后重开）不变
    pub fn in_memory() -> Self {
        Self {
            sessions_root: None,
            points: Mutex::new(std::collections::HashMap::new()),
        }
    }

    fn store(&self, scope_id: &str) -> Option<SnapshotStore> {
        self.sessions_root
            .as_ref()
            .map(|root| SnapshotStore::new(root, scope_id))
    }
}

impl EditSnapshotStore for SharedSnapshots {
    fn open_point(&self, scope_id: &str, agent_id: &str) -> Option<String> {
        let mut points = self.points.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((point, _)) = points.get(&(scope_id.to_string(), agent_id.to_string())) {
            return Some(point.clone());
        }
        let point = match self.store(scope_id) {
            Some(store) => store.open_point()?,
            None => format!(
                "{}-{}",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()?
                    .as_millis(),
                &uuid::Uuid::new_v4().simple().to_string()[..4]
            ),
        };
        points.insert(
            (scope_id.to_string(), agent_id.to_string()),
            (point.clone(), std::collections::HashSet::new()),
        );
        Some(point)
    }

    fn save_file(&self, scope_id: &str, agent_id: &str, path: &Path) -> bool {
        let mut points = self.points.lock().unwrap_or_else(|e| e.into_inner());
        let Some((point, seen)) = points.get_mut(&(scope_id.to_string(), agent_id.to_string()))
        else {
            return false;
        };
        let key = path.to_string_lossy().into_owned();
        if seen.contains(&key) {
            return true;
        }
        let stored = match self.store(scope_id) {
            Some(store) => store.save_file(point, path),
            None => true,
        };
        if stored {
            seen.insert(key);
        }
        stored
    }

    fn close_point(&self, scope_id: &str, agent_id: &str) {
        self.points
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&(scope_id.to_string(), agent_id.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 开点 → 存两文件 → 列表 → 恢复：内容逐字节还原；
    /// 恢复前状态另存（撤销自身可撤销）由调用方（Session::rewind）编排
    #[test]
    fn snapshot_roundtrip() {
        let root = tempfile::tempdir().expect("系统临时目录不可用");
        let store = SnapshotStore::new(root.path(), "session");
        let a = root.path().join("a.txt");
        let b = root.path().join("b.txt");
        std::fs::write(&a, "original-a").unwrap();
        std::fs::write(&b, "original-b").unwrap();

        let point = store.open_point().expect("开点");
        assert!(store.save_file(&point, &a));
        assert!(store.save_file(&point, &b));
        assert!(
            store.save_file(&point, &root.path().join("missing.txt")),
            "缺失也是可恢复状态"
        );

        let list = store.list_points();
        assert!(list.iter().any(|(id, _)| id == &point));
        let manifest = &list.iter().find(|(id, _)| id == &point).unwrap().1;
        assert_eq!(manifest.files.len(), 3);
        assert!(
            manifest
                .files
                .iter()
                .any(|entry| entry.path.ends_with("missing.txt") && !entry.was_present)
        );

        // 改动后恢复 → 原文回来
        std::fs::write(&a, "changed-a").unwrap();
        std::fs::write(&b, "changed-b").unwrap();
        let n = store.restore(&point).expect("恢复");
        assert_eq!(n, 3);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "original-a");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "original-b");
    }

    /// 不落盘的一份：开点、去重、关点后重开的行为面与落盘一致，不碰任何目录
    #[test]
    fn in_memory_snapshots_keep_the_point_lifecycle_without_a_disk() {
        let snapshots = SharedSnapshots::in_memory();
        let first = snapshots.open_point("scope", "agent").expect("开点");
        assert_eq!(
            snapshots.open_point("scope", "agent").as_deref(),
            Some(first.as_str()),
            "同一点复用"
        );
        assert!(snapshots.save_file("scope", "agent", Path::new("/nowhere/a.rs")));
        snapshots.close_point("scope", "agent");
        assert!(
            snapshots
                .open_point("scope", "agent")
                .is_some_and(|next| next != first),
            "关点后再开是新点"
        );
    }
}
