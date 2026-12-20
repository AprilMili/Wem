//! 钩子的共享句柄：内核用时读，业务热重载时换内容。
//!
//! RuntimeDeps 出生时拿到的是句柄而不是引擎本体：改 /hooks 不该等重开会话。
//! std RwLock 只护「当前是哪一份引擎」；读的一方克隆 Arc 再跨 await 使用，守卫不出方法

use std::sync::{Arc, RwLock};

use super::HookEngine;

#[derive(Clone)]
pub struct SharedHooks(Arc<RwLock<Arc<HookEngine>>>);

impl SharedHooks {
    pub fn new(engine: Arc<HookEngine>) -> Self {
        Self(Arc::new(RwLock::new(engine)))
    }

    /// 当前生效的一份。克隆出来的 Arc 可以跨 await；守卫不能
    pub fn get(&self) -> Arc<HookEngine> {
        self.0
            .read()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    /// 换内容：之后的每次 get 都是新的一份。已取过旧引擎的那一轮照旧用完——
    /// 收尾的 Post 判定与执行前的 Pre 判定用的是同一份 hook 集合
    pub fn replace(&self, engine: Arc<HookEngine>) {
        *self.0.write().unwrap_or_else(|error| error.into_inner()) = engine;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::hook::{Hook, HookEvent};

    /// 换过内容后 get 交回新的一份；换之前取走的那份不受影响
    #[test]
    fn replace_swaps_what_get_returns_without_mutating_earlier_reads() {
        let blocking = Arc::new(HookEngine::new(vec![Hook {
            event: HookEvent::Stop,
            command: "false".into(),
            applies: None,
        }]));
        let handle = SharedHooks::new(Arc::new(HookEngine::new(Vec::new())));
        let before = handle.get();
        assert!(!before.has_hooks_for(HookEvent::Stop));

        handle.replace(blocking.clone());
        assert!(
            handle.get().has_hooks_for(HookEvent::Stop),
            "新取的看得到新引擎"
        );
        assert!(
            !before.has_hooks_for(HookEvent::Stop),
            "换之前取走的那份还是旧的"
        );
    }
}
