//! 工具能力包 — 产品塞给工具的能力，平台不认识它的内容。
//!
//! ToolContext.capabilities 是个 Any：内核只负责把它从装配点原样带到每次
//! 工具调用；起进程、查作业、投收件箱是产品能力，住在这里，工具经本文件的
//! 扩展方法取回。只有会话装配会构造 ToolContext，所以取回一定成功。
//! 收件箱只露一个口（WakeupSink）：工具说「多久之后叫谁、说什么」，投递、排队
//! 与取消归会话的收件箱——工具不认识会话

use std::sync::Arc;
use std::time::Duration;

use tokio_util::sync::CancellationToken;
use wem_agent_core::agent::background::BackgroundRegistry;
use wem_agent_core::agent::tools::ToolContext;

use crate::agent::process::ProcessExecutor;

/// 到点唤醒的出口。agent_id 是调用方自己的 id，主 agent 记 None 还是记 id 由
/// 实现按产品的键约定定；cancel 先到（会话销毁）就不投
pub(crate) trait WakeupSink: Send + Sync {
    fn wakeup_after(
        &self,
        agent_id: &str,
        after: Duration,
        text: String,
        cancel: CancellationToken,
    );
}

pub(crate) struct ToolCapabilities {
    pub background: Arc<ProcessExecutor>,
    pub tasks: Arc<BackgroundRegistry>,
    /// 会话收件箱：定时器这类「到点叫人」的工具从这里投
    pub inbox: Arc<dyn WakeupSink>,
}

fn tool_capabilities(ctx: &ToolContext) -> &ToolCapabilities {
    ctx.capabilities
        .downcast_ref::<ToolCapabilities>()
        .expect("ToolContext.capabilities 必须是会话装配塞入的 ToolCapabilities")
}

pub(crate) trait ToolContextCapabilities {
    fn background(&self) -> &Arc<ProcessExecutor>;
    fn tasks(&self) -> &Arc<BackgroundRegistry>;
    fn inbox(&self) -> &Arc<dyn WakeupSink>;
}

impl ToolContextCapabilities for ToolContext {
    fn background(&self) -> &Arc<ProcessExecutor> {
        &tool_capabilities(self).background
    }

    fn tasks(&self) -> &Arc<BackgroundRegistry> {
        &tool_capabilities(self).tasks
    }

    fn inbox(&self) -> &Arc<dyn WakeupSink> {
        &tool_capabilities(self).inbox
    }
}
