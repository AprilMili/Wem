//! 压缩策略注册表：配置里能写出来的策略名，与按名取实现。
//! 校验（拒绝未知名）与装配（按名选实现）都从这里取——名字只有这一份清单

use std::sync::Arc;

use super::strategy::{CompactionStrategy, ThresholdStrategy};

/// 默认的压缩策略：压缩线、热区、窗口一半那套判据。没配策略名时装的就是它
pub const THRESHOLD_STRATEGY: &str = "threshold";

/// 配置里能写出来的压缩策略名
pub const COMPACTION_STRATEGIES: &[&str] = &[THRESHOLD_STRATEGY];

/// 按名取压缩策略的实现。None = 不认识这个名字——校验期就该拦住，装配期是兜底
pub fn compaction_strategy(name: &str) -> Option<Arc<dyn CompactionStrategy>> {
    match name {
        THRESHOLD_STRATEGY => Some(Arc::new(ThresholdStrategy)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 名字只有一份清单：配置里能写的每个策略名都取得到实现
    #[test]
    fn every_advertised_compaction_strategy_resolves() {
        for name in COMPACTION_STRATEGIES {
            assert!(
                compaction_strategy(name).is_some(),
                "清单里的「{name}」取不到实现"
            );
        }
        assert!(compaction_strategy("magic").is_none());
    }
}
