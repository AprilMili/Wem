//! 事件补发时的参数归一：消息记录可能存着旧形状，按工具自己的声明搬成规范形状。
//! 归一规则住在各工具的 `Tool::normalize_input`，这里只提供「按名字找到工具」的闭包

use std::sync::Arc;

use wem_agent_core::agent::events::event_stream::ArgsNormalizer;
use wem_agent_core::agent::tools::ToolRegistry;

pub(crate) fn args_normalizer(registry: Arc<ToolRegistry>) -> ArgsNormalizer {
    Arc::new(move |name: &str, args: &mut serde_json::Value| {
        registry
            .get(name)
            .and_then(|entry| entry.tool().normalize_input(args))
    })
}
