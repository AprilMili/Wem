//! 会话的生命周期：惰性装载、闲置换出、显式卸载、销毁，卸载后停泊的会话通道，
//! 以及退休判定（daemon 退出前问一句还有没有活没做完）。

use super::*;

impl SessionRegistry {
    /// 惰性装载：DB 有此会话且不在内存 → 重放消息历史恢复 → 驻留。
    /// 已活跃直接成功；DB 无此会话返回 false。消息投影在主 agent 的
    /// ContextManager 里，要内容走 agent_history / agent_snapshot
    pub async fn load_session(&self, id: &str) -> bool {
        if self
            .get_session(id)
            .is_some_and(|session| !session.is_closing())
        {
            return true;
        }
        let ticket = self.begin_session_gate(id);
        let _gate_guard = ticket.lock().await;
        if let Some(session) = self.get_session(id) {
            return !session.is_closing();
        }
        self.load_session_locked(id)
    }

    /// 会话门内的事务体。调用方负责持有本次 SessionTicket 的互斥锁；
    /// 事务的所有提前返回都由 ticket 的 Drop 收口。
    fn load_session_locked(&self, id: &str) -> bool {
        let Some(db) = self.deps.db.as_ref() else {
            return false;
        };
        // 索引行存在（正常）或有消息历史（孤儿：创建后从未发消息、索引行缺）都
        // 装载；孤儿顺带补物化——重启后的 /resume 从此够得到它
        let indexed = match crate::repo::session_repo::exists(db, id) {
            Ok(indexed) => indexed,
            Err(error) => {
                tracing::error!(session = %id, %error, "装载会话：读取索引失败");
                return false;
            }
        };
        let main_agent_id = main_agent_key(id);
        let has_config = crate::repo::agent_repo::exists(db, &main_agent_id);
        let stored_folder = match crate::repo::session_repo::session_folder(db, id) {
            Ok(None) => None,
            Ok(Some(folder)) => Some((!folder.is_empty()).then_some(folder)),
            Err(error) => {
                tracing::error!(session = %id, %error, "装载会话：读取会话归属失败");
                return false;
            }
        };
        let has_messages = match crate::repo::session_repo::has_messages(db, &main_agent_id) {
            Ok(has_messages) => has_messages,
            Err(error) => {
                tracing::error!(session = %id, %error, "装载会话：读取消息存在性失败");
                return false;
            }
        };
        let orphan = !indexed && (has_config || has_messages);
        if !indexed && !orphan {
            return false;
        }
        if orphan
            && let Err(error) = crate::repo::session_repo::materialize(
                db,
                &main_agent_id,
                id,
                &crate::time::now_iso(),
            )
        {
            // 物化失败不阻断装载（会话本体可用），但索引行仍缺——留痕：
            // 重启后 /resume 依旧看不到它，排查至少有迹可循
            tracing::warn!(session = %id, %error, "孤儿会话索引物化失败：装载继续，列表暂缺此会话");
        }
        // 恢复 = 从表实例化：当前配置表恢复配置；日志派生失败时拒绝装载，
        // 不把坏流伪装成空会话
        let history = self.deps.main_agent_message_log(&main_agent_id, id);
        let snapshot_store =
            crate::agent::storage::SnapshotStore::new(&self.deps.sessions_root, id);
        let pending_restore = match snapshot_store.pending_restore() {
            Ok(intent) => intent,
            Err(error) => {
                tracing::error!(session = %id, %error, "恢复意向不可读，拒绝装载会话");
                return false;
            }
        };
        if let Some(intent) = pending_restore {
            let committed =
                match history.rewind_committed_after(intent.target_seq, intent.before_seq) {
                    Ok(committed) => committed,
                    Err(error) => {
                        tracing::error!(
                            session = %id,
                            %error,
                            "恢复未完成的回退前无法确认日志状态"
                        );
                        return false;
                    }
                };
            if let Err(error) = snapshot_store.recover_restore(committed) {
                tracing::error!(session = %id, %error, "恢复未完成的回退失败");
                return false;
            }
        }
        let mut viewed = match history.effective_messages() {
            Ok(viewed) => viewed,
            Err(error) => {
                tracing::error!(session = %id, %error, "装载会话：消息历史损坏");
                return false;
            }
        };
        // 崩溃恢复重投：读取消息记录、写消息、更新索引、销账在同一事务里完成。
        match history.claim_pending_queued_inputs(id) {
            Ok(messages) => viewed.extend(messages),
            Err(error) => {
                tracing::warn!(session = %id, %error, "装载会话：转正排队输入失败");
                return false;
            }
        }
        // 登记行读不出来就不装载：拿 default 顶上会让工作目录变空、模型回默认，
        // 后续逻辑全当真。与同段其它 repo 失败一样——留痕后放弃这次装载
        let record = match self.deps.db.as_ref() {
            Some(db) => match crate::repo::agent_repo::read_record(db, &main_agent_id) {
                Ok(Some(record)) => record,
                Ok(None) => {
                    tracing::error!(session = %id, "装载会话：主 agent 登记行缺失");
                    return false;
                }
                Err(error) => {
                    tracing::error!(session = %id, %error, "装载会话：读取主 agent 登记行失败");
                    return false;
                }
            },
            None => crate::agent::config::AgentRecord::default(),
        };
        let (background_rows, agent_rows) = if let Some(db) = self.deps.db.as_ref() {
            let background_rows = match crate::repo::background_repo::list_by_session(db, id) {
                Ok(rows) => rows,
                Err(error) => {
                    tracing::error!(session = %id, %error, "装载会话：读取后台任务失败");
                    return false;
                }
            };
            let agent_rows = match crate::repo::agent_repo::list_by_session(db, id) {
                Ok(rows) => rows,
                Err(error) => {
                    tracing::error!(session = %id, %error, "装载会话：读取子 agent 登记失败");
                    return false;
                }
            };
            (background_rows, agent_rows)
        } else {
            (Vec::new(), Vec::new())
        };
        let folder = stored_folder.unwrap_or_else(|| Session::derive_folder(&record));
        // 认领放在最后一步：前面任何一步失败时停泊的通道原地没动，订阅者不受影响
        let channels = self.unpark_channels(id);
        let channels = match self.assemble_session(id.to_string(), record, folder, viewed, channels)
        {
            Ok(channels) => channels,
            Err(error) => {
                tracing::error!(session = %id, %error, "装载会话：主 agent 出生检查不过");
                return false;
            }
        };
        let Some(session) = self.get_session(id) else {
            return false;
        };
        session.background.restore_history(&background_rows);
        session.restore_sub_agents(agent_rows, channels);
        // 会话回到了内存：名册可能与卸载前不一样（子 Agent 以休眠态恢复），
        // 推一次全量让还挂着的订阅者对齐
        session.signal_metadata();
        tracing::info!("会话 {id} 惰性装载完成");
        true
    }

    /// 认领停泊的通道；没有（第一次装载，或停泊流已经被回收）就当新会话建。
    /// 幂等：两种来源对调用方没有差别
    fn unpark_channels(&self, id: &str) -> SessionChannels {
        self.parked
            .remove(id)
            .map(|(_, channels)| channels)
            .unwrap_or_else(|| SessionChannels::fresh(self.new_main_stream(id)))
    }

    /// 参与某个 id 的会话门。users 在持有 DashMap entry 时递增，与
    /// SessionTicket::drop 的 remove_if 共用分片锁，避免“旧门已摘、新门
    /// 已创建但旧等待者仍在跑”的重复装载窗口。
    fn begin_session_gate(&self, id: &str) -> SessionTicket {
        let gate = {
            let entry = self
                .session_gates
                .entry(id.to_string())
                .or_insert_with(|| Arc::new(SessionGate::new()));
            entry
                .users
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            self.gates_active
                .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
            Arc::clone(entry.value())
        };
        SessionTicket {
            gates: self.session_gates.clone(),
            active: self.gates_active.clone(),
            id: id.to_string(),
            gate,
        }
    }

    /// 取会话对象（Arc 共享；调用方跨 await 持有安全）
    pub fn get_session(&self, id: &str) -> Option<Arc<Session>> {
        self.catalog.get(id)
    }

    /// daemon 能否退休：有装载中的门、或有会话仍被读、或有会话不能卸载，
    /// 都必须保持在线。判据只此一处
    pub async fn can_retire(&self) -> bool {
        if self.gates_active.load(std::sync::atomic::Ordering::Acquire) > 0 {
            return false;
        }
        let sessions = self.catalog.list();
        for session in sessions {
            if session.has_readers() {
                return false;
            }
            if !session.can_unload().await {
                return false;
            }
        }
        true
    }

    /// daemon 退休前调用：为每个仍在跑后台任务的会话落一条中断说明。
    /// 退休即进程退出，任务监视随之消失。
    /// 不写这条，模型下一轮只会看到 interrupted 状态位，却不知道任务为什么没了。
    /// 返回写入的任务总数。
    pub fn note_interrupted_tasks(&self) -> usize {
        self.catalog
            .list()
            .iter()
            .map(|session| session.note_tasks_interrupted_by_retirement())
            .sum()
    }

    /// daemon.activity 的第一半：有活在跑的会话数（在途 Run，或名下有跑着的任务）。
    /// 桌面端退出时据此决定能不能把 daemon 一起收掉——收掉就等于掐掉这些工作
    pub fn running_sessions(&self) -> usize {
        self.catalog
            .list()
            .iter()
            .filter(|session| session.is_running())
            .count()
    }

    /// daemon.activity 的第二半：在跑的后台任务数（后台命令、长时间工具）
    pub fn running_tasks(&self) -> usize {
        self.catalog
            .list()
            .iter()
            .map(|session| session.running_tasks())
            .sum()
    }

    /// 闲置回收一轮：闲置满 idle、且此刻可以卸载的会话全部换出内存，返回换出的
    /// 个数。顺手回收没人订阅的停泊通道。由维护循环调用（watchers）
    ///
    /// 门外先粗筛，进门再复查一遍：收集句柄到拿到门之间，这个会话可能刚被人
    /// 碰过、被别的路径卸掉或销毁。「可以卸载」（没有 Run、没有排队输入、没有
    /// 在途的写入与没到点的提醒）由卸载自己在写租约下判，这里不重复
    pub async fn unload_idle_sessions(&self, idle: Duration) -> usize {
        let mut unloaded = 0;
        for session in self.catalog.list() {
            if !session.is_idle_for(idle).await {
                continue;
            }
            let ticket = self.begin_session_gate(&session.id);
            let _gate = ticket.lock().await;
            let still_resident = self
                .get_session(&session.id)
                .is_some_and(|current| Arc::ptr_eq(&current, &session));
            if !still_resident || !session.is_idle_for(idle).await || !self.has_parking_slot() {
                continue;
            }
            if self.unload_loaded_session(session.clone()).await {
                tracing::info!(
                    session = %session.id,
                    "会话闲置卸载：runtime 已释放、通道停泊，下次访问时从库重建"
                );
                unloaded += 1;
            }
        }
        self.prune_parked_channels();
        unloaded
    }

    /// 停泊表还有没有位置（满了就不卸载，见 PARKED_CHANNELS_LIMIT）
    fn has_parking_slot(&self) -> bool {
        self.parked.len() < PARKED_CHANNELS_LIMIT
    }

    /// 回收没人看的停泊通道：停泊只为还挂着的订阅者存在，接收端没了它就没有
    /// 存在的理由
    fn prune_parked_channels(&self) {
        self.parked.retain(|_, channels| channels.has_subscribers());
    }

    /// 销毁会话：热会话先关闭入口、取消执行，并等待真实 Run 任务释放读租约；
    /// 取得生命周期写租约后才提交“删 DB + 删内存 + 删数据目录”。冷会话没有
    /// 运行期对象可等待，直接在同一会话门内删除持久事实。
    /// 子 agent 的对话记录（agent_messages 里键 = agent_id 的行）一并删——
    /// 它们只被成员表引用，会话亡了就是无主数据。
    pub async fn destroy_session(&self, id: &str) -> bool {
        let ticket = self.begin_session_gate(id);
        let _gate = ticket.lock().await;
        match self.get_session(id) {
            Some(session) => self.destroy_loaded_session(session).await,
            None => self.destroy_persistent_session(id),
        }
    }

    async fn destroy_loaded_session(&self, session: Arc<Session>) -> bool {
        let id = session.id.clone();
        // 已经进入关闭流程的会话也照样往下销毁：并发的销毁已被会话门排掉，
        // 这里要的是把持久事实删干净，不是抢「谁先关」
        let _ = session.begin_closing();
        let mut agent_ids = session.member_ids();
        session.shutdown().await;
        // 任务登记行由 Session 资源一起释放。
        if let Some(db) = self.deps.db.as_ref() {
            match crate::repo::agent_repo::list_by_session(db, &id) {
                Ok(rows) => agent_ids.extend(rows.into_iter().map(|row| row.id)),
                Err(error) => {
                    tracing::error!(session = %id, %error, "会话销毁：读取子 agent 登记失败");
                    return false;
                }
            }
        }
        agent_ids.sort();
        agent_ids.dedup();

        let mut facts_deleted = true;
        if let Some(db) = self.deps.db.as_ref()
            && let Err(error) = crate::repo::session_repo::delete_session_facts(db, &id, &agent_ids)
        {
            tracing::error!(session = %id, %error, "会话事实删除失败，内存实例仍会摘除");
            facts_deleted = false;
        }
        // 删除失败也要摘除内存实例：此时它已 closing、令牌已取消、后台已 shutdown，
        // 留在表里就是僵尸（装载被拒、投递无门，用户只能反复点销毁）。摘掉之后
        // 重试销毁会走冷路径 destroy_persistent_session，把残留事实再删一次
        let removed = self
            .catalog
            .remove_if(&id, |_, current| std::sync::Arc::ptr_eq(current, &session))
            .is_some();
        // 会话从此不存在：停泊的通道一并撤掉，订阅者收到通道关闭
        self.parked.remove(&id);
        // 事实没删干净时保留数据目录：消息与工具产物还在引用它
        if removed && facts_deleted {
            remove_session_data_dir(&self.deps.sessions_root, &id);
        }
        removed && facts_deleted
    }

    /// 冷会话销毁：没有 runtime / 任务表可取消，但事件流、agent_inputs、
    /// agents、background_tasks 与 sessions 索引仍是持久事实，必须原子删除。
    fn destroy_persistent_session(&self, id: &str) -> bool {
        let Some(db) = self.deps.db.as_ref() else {
            return false;
        };
        let main_agent_id = main_agent_key(id);
        let rows = match crate::repo::agent_repo::list_by_session(db, id) {
            Ok(rows) => rows,
            Err(error) => {
                tracing::error!(session = %id, %error, "冷会话销毁：读取子 agent 登记失败");
                return false;
            }
        };
        let has_agents = !rows.is_empty();
        let has_background = match crate::repo::background_repo::list_by_session(db, id) {
            Ok(rows) => !rows.is_empty(),
            Err(error) => {
                tracing::error!(session = %id, %error, "冷会话销毁：读取后台任务失败");
                return false;
            }
        };
        let mut agent_ids: Vec<String> = rows.into_iter().map(|row| row.id).collect();
        agent_ids.push(main_agent_id.clone());
        agent_ids.sort();
        agent_ids.dedup();
        let indexed = match crate::repo::session_repo::exists(db, id) {
            Ok(indexed) => indexed,
            Err(error) => {
                tracing::error!(session = %id, %error, "冷会话销毁：读取索引失败");
                return false;
            }
        };
        let has_main = crate::repo::agent_repo::exists(db, &main_agent_id);
        let has_messages = match crate::repo::session_repo::has_messages(db, &main_agent_id) {
            Ok(has_messages) => has_messages,
            Err(error) => {
                tracing::error!(session = %id, %error, "冷会话销毁：读取消息存在性失败");
                return false;
            }
        };
        if !indexed && !has_main && !has_messages && !has_agents && !has_background {
            return false;
        }
        if let Err(error) = crate::repo::session_repo::delete_session_facts(db, id, &agent_ids) {
            tracing::error!(session = %id, %error, "冷会话事实删除失败");
            return false;
        }
        // 会话从此不存在：停泊的通道一并撤掉，订阅者收到通道关闭
        self.parked.remove(id);
        remove_session_data_dir(&self.deps.sessions_root, id);
        true
    }

    /// 冷卸载：只把 Session 移出内存，消息历史、成员登记和任务事实保留在持久层；
    /// 事件流与元数据通道停泊到会话表名下，订阅不断。
    /// 有活跃 Run、排队输入、等待确认、运行中的后台任务或没到点的提醒时拒绝卸载。
    pub async fn unload_session(&self, id: &str) -> bool {
        let ticket = self.begin_session_gate(id);
        let _gate = ticket.lock().await;
        let Some(session) = self.get_session(id) else {
            return false;
        };
        self.unload_loaded_session(session).await
    }

    /// 卸载的事务体（调用方持有会话门）：关门 → 排干在途读者 → 收摊后台 →
    /// 摘出会话表 → 通道停泊。显式卸载与闲置卸载共用，差别只在进门之前的判据
    async fn unload_loaded_session(&self, session: Arc<Session>) -> bool {
        let id = session.id.clone();
        let Some(closing) = session.try_close().await else {
            return false;
        };
        // 写锁只用来「排干在途读者」：拿到它即已达标，closing 标志本身
        // 会挡住后来者（work_lease 取锁后会二次检查该标志）。
        // 继续持锁去 await shutdown() 会让之后每个读者永久排不上队。
        // 通知循环正是这样被饿死，表现是任务完成不再有人被叫醒，而运行中的一轮照常
        drop(closing);
        // 会话在内存里的东西全部收摊。还挂着的后台维护（在途的后台压缩）随之
        // 取消：不取消的话它攥着旧的上下文管理器跑到超时，为一个没人要的
        // 结果继续花 token
        session.session_cancel.cancel();
        session.background.shutdown().await;
        let channels = session.channels().await;
        let Some((_, removed_session)) = self
            .catalog
            .remove_if(&id, |_, current| Arc::ptr_eq(current, &session))
        else {
            session.reopen();
            return false;
        };
        self.parked.insert(id, channels);
        removed_session.stop_task_notifications();
        drop(removed_session);
        true
    }

    /// 等这个会话正在进行的生命周期事务（装载 / 卸载 / 销毁）在门里收尾。
    /// 命令入口撞上一个正在关闭的会话时用它：等卸载做完，再从库重建一份接活
    pub(crate) async fn wait_for_session_gate(&self, id: &str) {
        let ticket = self.begin_session_gate(id);
        drop(ticket.lock().await);
    }
}

/// 删除会话的数据目录（快照、上传、工具大结果都在这里）。
/// id 只允许是单一路径分量，根目录本身永不删除。
fn remove_session_data_dir(sessions_root: &Path, id: &str) {
    let name = std::path::Path::new(id);
    if id == "." || id == ".." || name.components().count() != 1 {
        tracing::warn!("拒绝删除非法会话数据目录: {id}");
        return;
    }
    let dir = sessions_root.join(id);
    if dir == sessions_root || !dir.starts_with(sessions_root) {
        tracing::warn!("拒绝删除越界会话数据目录: {}", dir.display());
        return;
    }
    if let Err(e) = std::fs::remove_dir_all(&dir)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!("删除会话数据目录失败（{}）: {e}", dir.display());
    }
}
