//! Chat 与 Responses 的工具声明线格式。
//!
//! 两种报文只差外层包不包一个 "function" 键，里面的 function 体是同一份。

use serde_json::Value;
use wem_agent_core::model::ToolDef;

/// 两种报文共用的 function 体：{name, description, parameters}
fn function_body(tool: &ToolDef) -> Value {
    serde_json::json!({
        "name": tool.name,
        "description": tool.description,
        "parameters": tool.input_schema,
    })
}

pub(crate) fn chat_tool_schema(tool: &ToolDef) -> Value {
    serde_json::json!({
        "type": "function",
        "function": function_body(tool),
    })
}

pub(crate) fn responses_tool_schema(tool: &ToolDef) -> Value {
    let Value::Object(body) = function_body(tool) else {
        // function_body 固定返回 object
        unreachable!("function_body 总是返回对象")
    };
    let mut out = serde_json::Map::new();
    out.insert("type".into(), Value::String("function".into()));
    out.extend(body);
    Value::Object(out)
}
