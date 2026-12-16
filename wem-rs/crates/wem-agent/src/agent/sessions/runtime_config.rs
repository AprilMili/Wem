//! 全局生效配置：一份快照整体替换。
//!
//! 热重载 = 构建好新的 [`RuntimeConfig`] 再一次换掉；读的一方拿到的是同一个
//! `Arc`，所以「新模型 + 旧钩子」这种半新半旧的组合在结构上不存在。
//! 逐 agent 的活配置表不在这里（那是每个 agent 的 `AgentConfig`）。

use std::sync::{Arc, RwLock};

use wem_agent_core::agent::hook::HookEngine;
use wem_agent_core::agent::runtime::RuntimeGlobals;

use crate::agent::endpoints::{Catalog, ModelSelection};
use crate::agent::harness::HarnessConfigTable;
use crate::agent::settings::ContextLimits;

/// 一次替换的全部内容：改配置就是换这一整份
#[derive(Clone)]
pub struct RuntimeConfig {
    pub catalog: Catalog,
    pub hooks: HookEngine,
    pub max_sub_agents: usize,
    pub idle_timeout_secs: u64,
    pub context_limits: ContextLimits,
    /// harness 配置表：与其余事实同一批替换，读到的永远是同一版本
    pub harness: HarnessConfigTable,
    /// 压缩这一路的选择（`[agent].compaction.model` 解析出来的）；None = 沿用会话模型
    pub compaction_selection: Option<ModelSelection>,
}

/// 快照的持有方式：读锁只护住「当前是哪个 Arc」，读到的内容永不原地改
pub type ConfigSnapshot = Arc<RwLock<Arc<RuntimeConfig>>>;

pub fn snapshot(config: RuntimeConfig) -> ConfigSnapshot {
    Arc::new(RwLock::new(Arc::new(config)))
}

/// 取当前快照（克隆 Arc，锁只在这一瞬间）
pub fn load(snapshot: &ConfigSnapshot) -> Arc<RuntimeConfig> {
    snapshot
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

/// 内核眼里的全局配置：读口落到同一份快照上
pub struct SessionGlobals(pub ConfigSnapshot);

impl RuntimeGlobals for SessionGlobals {
    fn hooks(&self) -> HookEngine {
        load(&self.0).hooks.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(version: usize) -> RuntimeConfig {
        RuntimeConfig {
            catalog: Catalog::from_endpoints(Vec::new()).expect("空端点表也应是合法注册表"),
            hooks: HookEngine::new(vec![]),
            max_sub_agents: version,
            idle_timeout_secs: version as u64,
            context_limits: ContextLimits::default(),
            harness: HarnessConfigTable::default(),
            compaction_selection: None,
        }
    }

    /// 热重载 = 一次替换：读的一方拿到的总是某一版的完整组合，
    /// 不会出现「新池上限 + 旧空闲超时」这种两次写之间的混搭
    #[test]
    fn reload_replaces_the_whole_snapshot_at_once() {
        let snap = snapshot(config(1));
        let reader = {
            let snap = snap.clone();
            std::thread::spawn(move || {
                let mut reads = 0usize;
                for _ in 0..2_000 {
                    let current = load(&snap);
                    // 同一版本的两种事实必须自洽：池上限与空闲超时来自同一份配置
                    assert_eq!(
                        current.max_sub_agents as u64, current.idle_timeout_secs,
                        "读到了跨版本的混搭组合"
                    );
                    reads += 1;
                }
                reads
            })
        };

        // 连续替换三次；每次都是构建好新值再一次写
        for version in 2..=4 {
            *snap.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(config(version));
        }
        let reads = reader.join().expect("读者线程不应 panic");
        assert_eq!(reads, 2_000, "每次读都成功且组合自洽");
    }

    /// 未替换前每次 load 返回同一个 Arc（同一版本的自洽组合）
    #[test]
    fn loads_before_a_reload_share_one_arc() {
        let snap = snapshot(config(1));
        let first = load(&snap);
        let second = load(&snap);
        assert!(Arc::ptr_eq(&first, &second), "同一版本应是同一个 Arc");
        *snap.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(config(2));
        let replaced = load(&snap);
        assert!(!Arc::ptr_eq(&first, &replaced), "替换后是新快照");
    }
}
