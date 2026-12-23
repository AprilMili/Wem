/// 客户端传递的用户当前状态，注入到 system prompt（环境层的来源）。
/// fork 时随上下文一起交给新 agent（内存里直接传，不序列化）
#[derive(Debug, Clone, Default)]
pub struct UserContext {
    /// IDE 集成上下文（客户端采集的原始终端/编辑器状态文本，进环境层）
    pub ide_context: Option<String>,
}
