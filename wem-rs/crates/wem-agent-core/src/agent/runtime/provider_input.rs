//! 发给模型的入参：一次模型调用的两个入参，以及内部形状 → 入参的投影。
//!
//! 真实请求与摘要请求共用这一份：摘要请求要命中 prompt cache，前缀必须与
//! 真实请求逐字节一致，投影规则各写一份就开始漂移。业务自定义的角色
//!（子 agent 汇报、系统提示、环境注入）在 ContextProject 实现里决定
//! 「翻译成什么」或「丢掉」，引擎不认识这些角色。

use crate::agent::message::{AgentMessage, MessageKind};
use crate::agent::runtime::context_entry::ContextEntry;
use crate::agent::runtime::model_context::ModelContext;
use crate::model::vocabulary::{ContentBlock, ModelMessage, Role};

/// 一次模型调用的两个入参：system 字段与按序的消息
pub struct ProviderInput {
    pub system: String,
    pub messages: Vec<ModelMessage>,
}

/// 一条消息记录怎么变成一条模型消息：角色按种类定，ToolResult 里的 artifact
/// 引用补进正文头部——模型看到的是「输出被截断、全文在哪个文件」，而不是一份
/// 没头没尾的结果
pub fn project_message(message: &AgentMessage) -> ModelMessage {
    let role = match message.kind() {
        MessageKind::Assistant => Role::Assistant,
        _ => Role::User,
    };
    let mut content = message.content().to_vec();
    for block in &mut content {
        if let ContentBlock::ToolResult {
            content: result,
            artifact: Some(artifact),
            ..
        } = block
        {
            result.insert(
                0,
                ContentBlock::Text {
                    text: artifact.model_reference(),
                },
            );
        }
    }
    ModelMessage { role, content }
}

/// 内部视图 → 模型输入的投影（system 与 messages 怎么拼由实现决定）
pub trait ContextProject: Send + Sync {
    fn project(&self, context: &ModelContext) -> ProviderInput;
}

/// 默认投影：System 条目与首次 Runtime 基线拼成 system 字段；消息、Hook 与
/// 后续 Runtime 更新按列表顺序投影成消息。结构不变量（基线在前缀、更新在尾部）
/// 由构造顺序保证：ModelContext 只在组装里构造，system 恒在最前
pub struct ContextProjector;

impl ContextProject for ContextProjector {
    fn project(&self, context: &ModelContext) -> ProviderInput {
        let mut system = context.system.clone();
        for entry in &context.entries {
            match entry {
                ContextEntry::Runtime {
                    initial: true,
                    content,
                } => {
                    if !system.is_empty() && !content.is_empty() {
                        system.push_str("\n\n");
                    }
                    system.push_str(content);
                }
                _ => {}
            }
        }
        let messages = context
            .entries
            .iter()
            .filter_map(|entry| match entry {
                ContextEntry::Message(message) => Some(project_message(message)),
                ContextEntry::Runtime {
                    initial: false,
                    content,
                } => Some(ModelMessage::user(content)),
                ContextEntry::Runtime { initial: true, .. } => None,
            })
            .collect();
        ProviderInput { system, messages }
    }
}
