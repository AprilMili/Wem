//! 打开着的工作空间、它们的锁，和重启时照着恢复的清单。

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;
use wem_knowledge::workspace::{Workspace, WorkspaceError};
use wem_protocol::wire::knowledge::WorkspaceInfoView;

use super::UseCaseError;
use super::knowledge_event::KnowledgeEvent;

/// 事件通道能攒多少条。没有人在收的时候，攒满了就丢最旧的。
const EVENT_BUFFER_MAX_EVENTS: usize = 64;

/// 句柄的前缀，后面跟序号：s1、s2。每打开一个新的工作空间，序号加一。
const HANDLE_PREFIX: &str = "s";

/// 打开一个文件夹成为工作空间失败。
#[derive(Debug, thiserror::Error)]
pub(crate) enum OpenError {
    #[error("打开 {path} 失败: {source}")]
    Workspace {
        path: PathBuf,
        #[source]
        // 工作空间的错误带着路径和底层错误，个头大，装进盒子再传
        source: Box<WorkspaceError>,
    },
    #[error("监听不了 {path}: {source}")]
    Watch {
        path: PathBuf,
        #[source]
        source: notify::Error,
    },
}

/// 打开过的工作空间的清单，落在数据目录的 workspaces.json。
#[derive(Serialize, Deserialize)]
struct WorkspaceManifest {
    workspaces: Vec<PathBuf>,
}

pub(crate) struct Knowledge {
    /// 打开着的工作空间，按句柄排。
    workspaces: Mutex<BTreeMap<String, Arc<OpenWorkspace>>>,
    /// 正在打开或初始化中的根（规范路径）。同根的后来者在这里等前面那次
    /// 扫完进表再复查，不会各扫一遍、各拿一个句柄。
    opening: Mutex<BTreeSet<PathBuf>>,
    opening_done: Condvar,
    /// 清单的读快照与写盘串行：两个并发打开各自快照，后写的那份不能盖掉先写的项
    manifest: Mutex<()>,
    /// 下一个句柄的序号。
    next: AtomicU64,
    /// 清单在哪。每次打开或关闭工作空间都把它重写一遍。
    registry_path: PathBuf,
    pub(super) events: broadcast::Sender<KnowledgeEvent>,
}

/// 一个打开着的工作空间：它的句柄和锁，还有盯着它文件夹的监听。
pub(super) struct OpenWorkspace {
    pub(super) info: WorkspaceInfoView,
    pub(super) workspace: Arc<Workspace>,
    /// 改文档的走这把锁。只读的拿工作空间就走。
    gate: Mutex<()>,
    /// 监听器放手就停。放在这里是为了让它活到这个工作空间被关掉。
    pub(super) watcher: Mutex<Option<notify::RecommendedWatcher>>,
}

impl Knowledge {
    /// daemon 启动时调用：照着清单把打开过的工作空间再打开一遍。
    ///
    /// 清单读不了，或者清单里的文件夹这会儿打不开，都记一条警告接着起。清单不动它们，
    /// 下次启动还在试。
    pub(crate) fn load(registry_path: &Path) -> Arc<Self> {
        let roots = read_registry(registry_path);
        // 通道不依赖运行时，建在这里；后面的监听要起任务，得在运行时里调
        let (events, _) = broadcast::channel(EVENT_BUFFER_MAX_EVENTS);
        let knowledge = Arc::new(Self {
            workspaces: Mutex::new(BTreeMap::new()),
            opening: Mutex::new(BTreeSet::new()),
            opening_done: Condvar::new(),
            manifest: Mutex::new(()),
            next: AtomicU64::new(1),
            registry_path: registry_path.to_path_buf(),
            events,
        });
        for root in &roots {
            if let Err(error) = knowledge.open_inner(root) {
                tracing::warn!(%error, "清单里的这个工作空间打不开，下一次启动再试");
            }
        }
        knowledge
    }

    /// 在一个文件夹里初始化工作空间，然后打开它。已经初始化过就直接打开。
    pub(crate) fn init(&self, root: &Path) -> Result<WorkspaceInfoView, OpenError> {
        let info = self.init_inner(root)?;
        self.persist();
        Ok(info)
    }

    /// 打开一个已经初始化过的工作空间。没有 `.wem` 的文件夹打不开，也不在里面写东西。
    pub(crate) fn open(&self, root: &Path) -> Result<WorkspaceInfoView, OpenError> {
        let info = self.open_inner(root)?;
        self.persist();
        Ok(info)
    }

    /// 关掉一个打开着的工作空间：从打开表里摘掉，停监听，等在手上的改动做完，
    /// 索引连接随后随引用放手关掉；清单里同步去掉它，下次启动不再恢复。
    ///
    /// 同一个根的打开与关闭靠 opening 名额排队，不引入新的锁序。句柄对不上时和
    /// 别的按句柄找的地方同一个说法，报找不到。
    pub(crate) fn close(&self, handle: &str) -> Result<(), UseCaseError> {
        let missing = || UseCaseError::NotFound(format!("没有打开句柄是 {handle} 的工作空间"));
        let opened = self.opened(handle).ok_or_else(missing)?;
        let root = opened.workspace.root().to_path_buf();
        // 关闭期间同一个根的打开等到这里收拾完再扫、再进表，不会拿到正在拆的句柄
        let _opening = self.begin_opening(&root);
        let opened = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(handle)
            .ok_or_else(missing)?;
        // 先停监听：回调线程不再往里塞事件，弱引用任务也就扫不到这个工作空间
        let watcher = opened
            .watcher
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(watcher);
        // 正在进行的 edit 或扫描拿着 gate：等它做完再返回，索引连接随后关掉
        drop(opened.gate.lock().unwrap_or_else(PoisonError::into_inner));
        self.persist();
        Ok(())
    }

    /// 打开着的工作空间，按文件夹的路径排。
    pub(crate) fn list(&self) -> Vec<WorkspaceInfoView> {
        let mut workspaces: Vec<WorkspaceInfoView> = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|opened| opened.info.clone())
            .collect();
        workspaces.sort_by(|a, b| a.root.cmp(&b.root));
        workspaces
    }

    /// 打开着的全部工作空间根（规范路径）：单文件接口凭它认出「这篇归知识库管」。
    pub(super) fn roots(&self) -> Vec<PathBuf> {
        self.workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|opened| opened.workspace.root().to_path_buf())
            .collect()
    }

    /// 按句柄找打开着的工作空间。找不到是句柄不对，比如这个工作空间已经被关掉。
    pub(super) fn opened(&self, handle: &str) -> Option<Arc<OpenWorkspace>> {
        self.workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(handle)
            .cloned()
    }

    /// 打开一个文件夹，扫一遍，开始监听，放进表里。已经打开着同一个文件夹的，交回它。
    fn open_inner(&self, root: &Path) -> Result<WorkspaceInfoView, OpenError> {
        self.open_with(Workspace::open, root)
    }

    /// 初始化一个文件夹成工作空间，后面照打开那条路走。
    fn init_inner(&self, root: &Path) -> Result<WorkspaceInfoView, OpenError> {
        self.open_with(Workspace::init, root)
    }

    /// 拿到工作空间（打开或初始化由调用方给的那个函数决定），扫一遍、起监听、进表。
    ///
    /// 同一个根同时只走一遍扫描：先到的在 opening 里占位，后到的等它结束再复查
    /// 表；拿到同一个根的两个句柄会让两把门各自放行并发改同一篇文档。
    fn open_with(
        &self,
        acquire: fn(&Path) -> Result<Workspace, WorkspaceError>,
        root: &Path,
    ) -> Result<WorkspaceInfoView, OpenError> {
        let workspace = acquire(root)
            .map(Arc::new)
            .map_err(|source| OpenError::Workspace {
                path: root.to_path_buf(),
                source: Box::new(source),
            })?;
        let _opening = self.begin_opening(workspace.root());
        if let Some(opened) = self.by_root(workspace.root()) {
            return Ok(opened.info.clone());
        }
        workspace.scan().map_err(|source| OpenError::Workspace {
            path: root.to_path_buf(),
            source: Box::new(source),
        })?;
        let number = self.next.fetch_add(1, Ordering::Relaxed);
        let name = workspace
            .root()
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        let info = WorkspaceInfoView {
            id: format!("{HANDLE_PREFIX}{number}"),
            root: workspace.root().to_string_lossy().into_owned(),
            name,
        };
        let opened = Arc::new(OpenWorkspace {
            info: info.clone(),
            workspace,
            gate: Mutex::new(()),
            watcher: Mutex::new(None),
        });
        self.watch(&opened)?;
        self.workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(info.id.clone(), opened);
        Ok(info)
    }

    /// 占住一个根的打开名额；已经有同根的在扫就等到它放手。返回的守卫在
    /// 扫描完成、进表之后（或中途失败离开时）放行下一个等待者。
    fn begin_opening(&self, root: &Path) -> Opening<'_> {
        let mut opening = self.opening.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if !opening.contains(root) {
                opening.insert(root.to_path_buf());
                break;
            }
            opening = self
                .opening_done
                .wait(opening)
                .unwrap_or_else(PoisonError::into_inner);
        }
        Opening {
            knowledge: self,
            root: root.to_path_buf(),
        }
    }

    /// 这个文件夹是不是已经打开着。
    fn by_root(&self, root: &Path) -> Option<Arc<OpenWorkspace>> {
        self.workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .find(|opened| opened.workspace.root() == root)
            .cloned()
    }

    /// 把打开着的工作空间写回清单。原子写走 config/file 那一份实现，写坏了也不毁原来那一份。
    fn persist(&self) {
        // 快照和写盘放在同一把锁里：后拿到锁的那次总能看见前一次的插入，不会用
        // 自己更旧的快照盖掉别的打开动作刚写进去的项
        let _serial = self.manifest.lock().unwrap_or_else(PoisonError::into_inner);
        let workspaces: Vec<PathBuf> = self
            .workspaces
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .map(|opened| opened.workspace.root().to_path_buf())
            .collect();
        let written = serde_json::to_value(WorkspaceManifest { workspaces })
            .map_err(|error| error.to_string())
            .and_then(|value| crate::config::file::write_json_atomic(&self.registry_path, &value));
        if let Err(error) = written {
            tracing::warn!(%error, "写不了工作空间的清单，下一次增删工作空间时再写");
        }
    }
}

/// 一个根的打开名额：放手时从 opening 里摘掉并叫醒等着的同根打开。
struct Opening<'a> {
    knowledge: &'a Knowledge,
    root: PathBuf,
}

impl Drop for Opening<'_> {
    fn drop(&mut self) {
        let mut opening = self
            .knowledge
            .opening
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        opening.remove(&self.root);
        self.knowledge.opening_done.notify_all();
    }
}

impl OpenWorkspace {
    /// 改文档的入口：拿着这个工作空间的锁做。闭包返回之前不要跨 await 持有它，这把锁是阻塞的。
    ///
    /// 错误类型跟着闭包走（E: From<WorkspaceError>）：闭包里就能把失败换成调用方的错误，
    /// 不用在外面按元组拆开再拼
    pub(super) fn edit<T, E: From<WorkspaceError>>(
        &self,
        use_it: impl FnOnce(&Workspace) -> Result<T, E>,
    ) -> Result<T, E> {
        // 锁被毒住，是别的线程拿着它的时候 panic 了。工作空间没有会被改坏的内部状态，
        // 每个方法都是读文件、写文件、动索引，接着用是安全的
        let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        use_it(&self.workspace)
    }

    /// 只读地拿工作空间。只碰索引和读文件的事才可以从这里走，不然就和一个正在改文档的人撞上。
    /// 取块的悬浮预览、读资源的字节走它。
    pub(super) fn read(&self) -> &Workspace {
        &self.workspace
    }
}

/// 读清单。文件不在，或者读出来不是清单的样子，都当作一个工作空间都没打开过。
fn read_registry(path: &Path) -> Vec<PathBuf> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::warn!(%error, "工作空间的清单读不了，先当一个工作空间都没打开过");
            return Vec::new();
        }
    };
    match serde_json::from_str::<WorkspaceManifest>(&text) {
        Ok(registry) => registry.workspaces,
        Err(error) => {
            tracing::warn!(%error, "工作空间的清单不是它该有的样子，先当一个工作空间都没打开过");
            Vec::new()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::{Arc, Barrier};
    use std::time::Duration;

    use wem_knowledge::wemd::{Package, parse};
    use wem_knowledge::workspace::Workspace;

    use super::{Knowledge, WorkspaceManifest};
    use crate::knowledge::KnowledgeEvent;

    /// 打开过的工作空间记在清单里：重启照着它再打开一遍。清单里的文件夹这会儿
    /// 打不开就记一条警告照常起，清单不动它，下次还在
    #[tokio::test]
    async fn opened_workspaces_are_remembered_across_a_restart() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("笔记");
        std::fs::create_dir_all(&folder).unwrap();
        let registry = home.path().join("workspaces.json");

        let first = Knowledge::load(&registry);
        assert!(first.list().is_empty(), "清单还没有，一个工作空间都没有");
        let info = first.init(&folder).unwrap();
        assert!(registry.is_file(), "打开过就记进清单");
        assert!(std::fs::read_to_string(&registry).unwrap().contains("笔记"));
        assert!(info.root.ends_with("笔记"));
        assert_eq!(info.name, "笔记");
        assert!(
            !info.root.starts_with("\\\\?\\"),
            "路径是规范之后的，不带长路径前缀: {}",
            info.root
        );

        // 重启：照着清单再打开一遍，还是同一个文件夹，句柄是新的
        let second = Knowledge::load(&registry);
        let listed = second.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].root, info.root);
        assert_eq!(listed[0].name, "笔记");

        // 清单里的文件夹这会儿打不开：记一条警告照常起，清单不动它，下次还在
        let missing = r#"{"workspaces":["Z:/没有这个文件夹"]}"#;
        std::fs::write(&registry, missing).unwrap();
        let third = Knowledge::load(&registry);
        assert!(third.list().is_empty());
        assert_eq!(
            std::fs::read_to_string(&registry).unwrap(),
            missing,
            "清单原样留着"
        );
    }

    /// 同根同时打开两次：只扫描一次、只进表一次，两个调用方拿到同一个句柄
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_opens_of_one_folder_share_one_workspace() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("笔记");
        std::fs::create_dir_all(&folder).unwrap();
        Workspace::init(&folder).unwrap();
        add_packages(&folder, 60);
        let registry = home.path().join("workspaces.json");
        let knowledge = Knowledge::load(&registry);
        let barrier = Arc::new(Barrier::new(2));

        let open = |knowledge: Arc<Knowledge>,
                    folder: std::path::PathBuf,
                    barrier: Arc<Barrier>| async move {
            tokio::task::spawn_blocking(move || {
                barrier.wait();
                knowledge.open(&folder)
            })
            .await
            .unwrap()
        };
        let (first, second) = tokio::join!(
            open(knowledge.clone(), folder.clone(), barrier.clone()),
            open(knowledge.clone(), folder.clone(), barrier),
        );
        let first = first.expect("第一次打开");
        let second = second.expect("并发的那次打开");

        assert_eq!(first.id, second.id, "并发打开拿到同一个句柄");
        let listed = knowledge.list();
        assert_eq!(listed.len(), 1, "表里只有这一个工作空间: {listed:?}");
        let manifest: WorkspaceManifest =
            serde_json::from_str(&std::fs::read_to_string(&registry).unwrap()).unwrap();
        assert_eq!(manifest.workspaces.len(), 1, "清单里也只记一次");
        assert_eq!(
            manifest.workspaces[0].to_string_lossy(),
            listed[0].root,
            "清单里记的是这个根"
        );
    }

    /// 并发打开不同根：每次打开都重写清单，最后一次写下的必须包含全部项
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_opens_keep_every_workspace_in_the_manifest() {
        let home = tempfile::tempdir().unwrap();
        let folders: Vec<_> = (0..12)
            .map(|index| {
                let folder = home.path().join(format!("空间{index}"));
                std::fs::create_dir_all(&folder).unwrap();
                Workspace::init(&folder).unwrap();
                folder
            })
            .collect();
        let registry = home.path().join("workspaces.json");
        let knowledge = Knowledge::load(&registry);
        let barrier = Arc::new(Barrier::new(folders.len()));

        let handles: Vec<_> = folders
            .iter()
            .cloned()
            .map(|folder| {
                let knowledge = knowledge.clone();
                let barrier = barrier.clone();
                tokio::task::spawn_blocking(move || {
                    barrier.wait();
                    knowledge.open(&folder)
                })
            })
            .collect();
        for handle in handles {
            handle.await.unwrap().expect("打开");
        }

        assert_eq!(knowledge.list().len(), folders.len());
        let manifest: WorkspaceManifest =
            serde_json::from_str(&std::fs::read_to_string(&registry).unwrap()).unwrap();
        let mut roots: Vec<String> = manifest
            .workspaces
            .iter()
            .map(|root| root.to_string_lossy().into_owned())
            .collect();
        roots.sort();
        let mut expected: Vec<String> =
            knowledge.list().into_iter().map(|info| info.root).collect();
        expected.sort();
        assert_eq!(roots, expected, "清单不丢任何打开的项");
    }

    /// 往文件夹里放若干合法包，把一次扫描拉长到足够让两次并发打开真正重叠
    fn add_packages(folder: &Path, count: usize) {
        for index in 0..count {
            let text = format!(
                "{{\"id\":\"d-{index}\",\"type\":\"doc\",\"title\":\"标题{index}\",\"children\":[\n  {{\"id\":\"p-{index}\",\"type\":\"paragraph\",\"content\":\"正文 {index}\"}}\n]}}\n"
            );
            let package = Package::new(parse(&text).unwrap());
            package
                .save(&folder.join(format!("文档{index}.wemd")))
                .unwrap();
        }
    }

    /// 往文件夹里放一篇指定身份与标题的合法包
    fn add_package(folder: &Path, name: &str, id: &str, title: &str) {
        let text = format!(
            "{{\"id\":\"{id}\",\"type\":\"doc\",\"title\":\"{title}\",\"children\":[\n  {{\"id\":\"{id}-p\",\"type\":\"paragraph\",\"content\":\"正文\"}}\n]}}\n"
        );
        Package::new(parse(&text).unwrap())
            .save(&folder.join(name))
            .unwrap();
    }

    /// 关闭：列表里没有它、句柄不再认、清单同步去掉、监听停掉；再打开是新句柄，
    /// 关闭期间写进去的文档靠重新扫一遍收进来
    #[tokio::test]
    async fn closing_a_workspace_stops_its_watcher_and_reopening_scans_again() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("笔记");
        std::fs::create_dir_all(&folder).unwrap();
        Workspace::init(&folder).unwrap();
        let registry = home.path().join("workspaces.json");
        let knowledge = Knowledge::load(&registry);
        let handle = knowledge.open(&folder).unwrap().id;
        let mut events = knowledge.subscribe();

        // 监听开着的时候：外面放进一篇文档，能收到变更
        add_package(&folder, "一.wemd", "d-one", "一");
        let event = tokio::time::timeout(Duration::from_secs(5), events.recv())
            .await
            .expect("监听应发变更")
            .unwrap();
        assert!(
            matches!(event, KnowledgeEvent::Changed { ref doc_id, .. } if doc_id == "d-one"),
            "{event:?}"
        );

        knowledge.close(&handle).unwrap();
        assert!(knowledge.list().is_empty(), "关掉后列表里没有它");
        assert!(knowledge.opened(&handle).is_none(), "这个句柄不再认");
        assert!(
            knowledge.list_documents(&handle).is_err(),
            "拿旧句柄列文档也找不到"
        );
        let manifest: WorkspaceManifest =
            serde_json::from_str(&std::fs::read_to_string(&registry).unwrap()).unwrap();
        assert!(
            manifest.workspaces.is_empty(),
            "清单里同步去掉，下次启动不再恢复"
        );

        // 监听停了：关掉之后再放一篇文档，不再有变更通知
        add_package(&folder, "二.wemd", "d-two", "二");
        assert!(
            tokio::time::timeout(Duration::from_millis(800), events.recv())
                .await
                .is_err(),
            "关掉后外部改动不再发通知"
        );

        // 再打开同一个文件夹：新句柄，重新扫出关闭期间写进去的文档
        let reopened = knowledge.open(&folder).unwrap();
        assert_ne!(reopened.id, handle, "再打开是新句柄");
        let mut paths: Vec<String> = knowledge
            .list_documents(&reopened.id)
            .unwrap()
            .into_iter()
            .map(|doc| doc.path)
            .collect();
        paths.sort();
        assert_eq!(paths, vec!["一.wemd", "二.wemd"], "再开就重新扫");

        // 旧句柄在重新打开之后也还是找不到
        let stale = knowledge.list_documents(&handle).unwrap_err();
        assert!(
            matches!(stale, crate::knowledge::UseCaseError::NotFound(_)),
            "{stale}"
        );
    }

    /// 同一个根同时关闭和重新打开：靠 opening 名额排队，不卡死，留下来或重新建的状态
    /// 与清单一致，最终拿到的句柄能用
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn closing_and_reopening_the_same_folder_at_once_does_not_deadlock() {
        let home = tempfile::tempdir().unwrap();
        let folder = home.path().join("笔记");
        std::fs::create_dir_all(&folder).unwrap();
        Workspace::init(&folder).unwrap();
        add_packages(&folder, 8);
        let registry = home.path().join("workspaces.json");
        let knowledge = Knowledge::load(&registry);
        let handle = knowledge.open(&folder).unwrap().id;
        let barrier = Arc::new(Barrier::new(2));

        let close = {
            let knowledge = knowledge.clone();
            let barrier = barrier.clone();
            let handle = handle.clone();
            tokio::task::spawn_blocking(move || {
                barrier.wait();
                knowledge.close(&handle)
            })
        };
        let reopen = {
            let knowledge = knowledge.clone();
            let barrier = barrier.clone();
            let folder = folder.clone();
            tokio::task::spawn_blocking(move || {
                barrier.wait();
                knowledge.open(&folder)
            })
        };
        let (closed, reopened) = tokio::time::timeout(Duration::from_secs(5), async {
            tokio::join!(close, reopen)
        })
        .await
        .expect("并发关闭和打开不该卡死");
        closed.unwrap().expect("关闭应成功");
        let reopened = reopened.unwrap().expect("打开应成功");

        let listed = knowledge.list();
        let manifest: WorkspaceManifest =
            serde_json::from_str(&std::fs::read_to_string(&registry).unwrap()).unwrap();
        assert_eq!(listed.len(), manifest.workspaces.len(), "打开表和清单一致");
        if let Some(info) = listed.first() {
            assert_eq!(info.root, reopened.root, "留下的就是重新打开的那个");
        }
        let handle_now = match listed.first() {
            Some(info) => info.id.clone(),
            None => knowledge.open(&folder).unwrap().id,
        };
        assert!(
            knowledge.list_documents(&handle_now).is_ok(),
            "最终拿到的句柄能用"
        );
    }
}
