//! 最小可运行例子：没有会话、没有数据库，起一个 agent、问一句话、打印回答。
//!
//! 运行前设置环境变量 WEM_EXAMPLE_API_KEY（下面这个端点是智谱 open.bigmodel.cn 的 key）：
//!
//! ```text
//! WEM_EXAMPLE_API_KEY=... cargo run -p wem-agent --example hello
//! ```
//!
//! 换别的服务商只改 endpoint 那几行：地址、协议、模型名、窗口与输出上限。

use wem_agent::agent::assembly::AgentBuilder;
use wem_agent::agent::catalog::EndpointInfo;
use wem_agent_core::model::ModelApiKind;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let api_key = std::env::var("WEM_EXAMPLE_API_KEY")
        .map_err(|_| "请先设置 WEM_EXAMPLE_API_KEY（服务商的 API key）")?;

    // 模型名必给；端点、工具、系统提示、预算按需。不调 tools = 全部内置工具。
    // 产物（工具超大输出的落盘文件）落在数据根下：例子用当前目录，产品用 wem 的数据根
    let data_root = std::env::current_dir()?;
    let agent = AgentBuilder::new("glm-4.6")
        .endpoint(
            EndpointInfo::new(
                "zhipu",
                "https://open.bigmodel.cn/api/anthropic",
                ModelApiKind::AnthropicMessages,
            )
            .key(api_key)
            // 窗口与输出上限必给：预算按它们算，不许默认成某一档
            .model("glm-4.6", 200_000, 16_384),
        )
        .build(&data_root)?;

    // 问一句、答一句：句柄内部订阅事件流、投递、拼文字、等这一轮收尾
    let reply = agent.prompt("用一句话介绍你自己").await?;
    println!("{}", reply.text);
    Ok(())
}
