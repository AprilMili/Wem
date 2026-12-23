//! ModelApi 契约：模型要会什么。
//!
//! 三家报文的实现在 wem-provider（一个报文一个文件），这里只留接口本身：内核只认
//! 这个接口，不认识任何一家报文。

use async_trait::async_trait;

use crate::model::model_error::ModelApiError;
use crate::model::stream::GenerationStream;
use crate::model::tool_def::ToolDef;
use crate::model::vocabulary::model_message::ModelMessage;

/// 模型接口：把一家服务商的接口方言（OpenAI Chat Completions / Responses /
/// Anthropic Messages）收成同一套内部形状。
///
/// 「协议」这个词留给 wem-protocol 那一层（客户端与 daemon 的线上协议）——两个
/// protocol 毫无关系，所以这里叫模型接口。
///
/// 模型与生成参数已经包含在构造时的 wem-provider 的 EndpointConfig 中：一个实例
/// 对应一份构造时定下的配置快照，实例自己不再读会话设置；换配置由 ModelSelector
/// 交出新实例。
#[async_trait]
pub trait ModelApi: Send + Sync {
    async fn stream_generation(
        &self,
        system: &str,
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<GenerationStream, ModelApiError>;

    /// 一次性生成：等完整文本再返回。
    ///
    /// 与流式接口同形（system + messages + tools）：摘要这类调用要复用前缀
    /// 缓存，工具定义必须一致——缓存按 tools → system → messages 比对，
    /// 少带一段，后面整段历史都按全价重算
    async fn complete_generation(
        &self,
        system: &str,
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<String, ModelApiError>;
}
