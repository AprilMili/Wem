//! 跨 Agent 共享的执行资源——平台自己要用的那一半。
//!
//! 后台钩子由内核定义；产品的能力包（任务登记、后台执行……）平台不认识
//! 内容，装配方放进来、工具自己取回。由装配层创建一次，再分别注入 Session
//! 和 AgentLoop。

use std::sync::Arc;

use crate::agent::background::BackgroundWork;

pub struct ExecutionResources {
    pub background: Arc<dyn BackgroundWork>,
    /// 产品的能力包：平台不解释，工具自己取回（wem-agent 的 ToolCapabilities）
    pub capabilities: Arc<dyn std::any::Any + Send + Sync>,
}

impl ExecutionResources {
    pub fn new(
        background: Arc<dyn BackgroundWork>,
        capabilities: Arc<dyn std::any::Any + Send + Sync>,
    ) -> Self {
        Self {
            background,
            capabilities,
        }
    }

    /// 无后台作业、无产品能力包：独立装配与测试用。依赖能力包的工具
    ///（如 shell_exec）执行时取不到能力包会报错，不依赖它的工具照常
    pub fn without_capabilities() -> Self {
        struct NoBackground;

        #[async_trait::async_trait]
        impl BackgroundWork for NoBackground {
            async fn has_running(&self, _agent_id: &str) -> bool {
                false
            }
        }

        Self::new(Arc::new(NoBackground), Arc::new(()))
    }
}
