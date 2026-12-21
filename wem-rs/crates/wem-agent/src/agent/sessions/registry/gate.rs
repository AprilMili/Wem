//! 会话生命周期互斥门：load / unload / destroy 三件事在同一门内串行，门按参与者计数，
//! 最后一个离开者删除表项。

use super::*;

/// 会话生命周期互斥门（load / unload / destroy 共用）。
pub(super) struct SessionGate {
    lock: tokio::sync::Mutex<()>,
    pub(super) users: std::sync::atomic::AtomicUsize,
}

impl SessionGate {
    pub(super) fn new() -> Self {
        Self {
            lock: tokio::sync::Mutex::new(()),
            users: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

/// 会话门参与票：持有者参与同一个 session 的生命周期串行化，Drop 时撤销
/// 参与计数；最后一个参与者负责摘除门表项。
pub(super) struct SessionTicket {
    pub(super) gates: Arc<DashMap<String, Arc<SessionGate>>>,
    pub(super) active: Arc<std::sync::atomic::AtomicUsize>,
    pub(super) id: String,
    pub(super) gate: Arc<SessionGate>,
}

impl SessionTicket {
    pub(super) async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.gate.lock.lock().await
    }
}

impl Drop for SessionTicket {
    fn drop(&mut self) {
        self.gate
            .users
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        self.active
            .fetch_sub(1, std::sync::atomic::Ordering::AcqRel);
        // users 的递减与摘表必须让 entry 分片锁做线性化：若新的参与者已在
        // 取得门之后递增 users，remove_if 会看到非零而保留表项。
        self.gates.remove_if(&self.id, |_, gate| {
            std::sync::Arc::ptr_eq(gate, &self.gate)
                && gate.users.load(std::sync::atomic::Ordering::Acquire) == 0
        });
    }
}
