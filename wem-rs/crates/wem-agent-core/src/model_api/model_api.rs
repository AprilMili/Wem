use async_trait::async_trait;

use crate::model_api::error::ModelApiError;
use crate::model_api::stream::GenerationStream;
use crate::model_api::tool_def::ToolDef;
use crate::vocabulary::message::ProtocolMessage;

/// 模型接口：把一家服务商的接口方言（OpenAI Chat Completions / Responses /
/// Anthropic Messages）收成同一套内部形状。
///
/// 「协议」这个词留给 wem-protocol 那一层（客户端与 daemon 的线上协议）——两个
/// protocol 毫无关系，所以这里叫模型接口。
///
/// 模型与生成参数已经包含在构造时的 EndpointConfig 中：一个实例对应一份 Turn
/// 配置快照，Step 之间不会重新读取会话设置。
#[async_trait]
pub trait ModelApi: Send + Sync {
    async fn stream_generation(
        &self,
        system: &str,
        messages: &[ProtocolMessage],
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
        messages: &[ProtocolMessage],
        tools: &[ToolDef],
    ) -> Result<String, ModelApiError>;

    /// 这一路调用由谁在服务（端点 id 或「auto」）：内核不解释它，
    /// 只随用量事件原样报给界面——「现在实际用的是哪一家」只能由它自己说，
    /// 从配置反推的话，切过去之后界面还显示旧的。协议实现不认识自己的名字，默认 None
    fn name(&self) -> Option<String> {
        None
    }
}
