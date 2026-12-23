use serde::{Deserialize, Serialize};

/// 工具声明：交给模型接口的名字、说明与参数 JSON Schema。
/// 两种报文的线格式（Chat 与 Responses）在 wem-provider 里投影。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}
