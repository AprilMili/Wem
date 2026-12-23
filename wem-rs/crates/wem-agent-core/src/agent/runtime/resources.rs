//! 会话级共享的执行资源：一个产品能力包（wem-agent 的 ToolCapabilities——后台作业
//! 的登记、执行器与通知收件箱），同一会话的主 agent 与子 agent 共用同一份，不是
//! 每个 agent 自己的。内核不解释内容：装配方放进来，工具自己取回。

use std::sync::Arc;

pub struct ExecutionResources {
    /// 产品的能力包：平台不解释，工具自己取回（wem-agent 的 ToolCapabilities）
    pub capabilities: Arc<dyn std::any::Any + Send + Sync>,
}

impl ExecutionResources {
    pub fn new(capabilities: Arc<dyn std::any::Any + Send + Sync>) -> Self {
        Self { capabilities }
    }

    /// 无产品能力包：独立装配与测试用。依赖能力包的工具
    ///（如 shell_exec）执行时取不到能力包会报错，不依赖它的工具照常
    pub fn without_capabilities() -> Self {
        Self::new(Arc::new(()))
    }
}
