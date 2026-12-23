//! 配置 JSON 与表单的互转：agent.config.read 的 JSON → 表单，
//! 表单 → agent.config.write 的 JSON。

use serde_json::{Value, json};

use super::endpoint_form::{EndpointForm, ModelForm};
use super::form_state::ConfigFormState;
use super::mcp_form::McpServerForm;

/// agent.config.read 的 JSON（api_key 打码）→ 表单
pub fn from_json(agent: &Value) -> ConfigFormState {
    let mut form = ConfigFormState::new();
    form.model = agent
        .get("model")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    if let Some(arr) = agent.get("endpoints").and_then(|v| v.as_array()) {
        for p in arr {
            let models = p
                .get("models")
                .and_then(|v| v.as_array())
                .map(|ms| {
                    ms.iter()
                        .map(|m| match m {
                            Value::String(s) => ModelForm::blank(s),
                            obj => {
                                let mut f = ModelForm::blank(
                                    obj.get("id").and_then(|i| i.as_str()).unwrap_or_default(),
                                );
                                // 能力块（新形状）
                                if let Some(c) = obj.get("capabilities") {
                                    f.context_window = c
                                        .get("context_window")
                                        .and_then(|v| v.as_u64())
                                        .unwrap_or(0)
                                        as u32;
                                    f.max_output =
                                        c.get("max_output").and_then(|v| v.as_u64()).unwrap_or(0)
                                            as u32;
                                    f.image = c
                                        .pointer("/input/image")
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false);
                                    f.thinking_levels = c
                                        .get("thinking_levels")
                                        .and_then(|v| v.as_array())
                                        .map(|a| {
                                            a.iter()
                                                .filter_map(|v| v.as_str())
                                                .collect::<Vec<_>>()
                                                .join(",")
                                        })
                                        .unwrap_or_default();
                                    f.cost_in = c
                                        .pointer("/cost/input_per_million")
                                        .and_then(|v| v.as_f64())
                                        .map(|v| v.to_string())
                                        .unwrap_or_default();
                                    f.cost_out = c
                                        .pointer("/cost/output_per_million")
                                        .and_then(|v| v.as_f64())
                                        .map(|v| v.to_string())
                                        .unwrap_or_default();
                                    f.tool_updates = c
                                        .get("tool_updates")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("none")
                                        .to_string();
                                } else {
                                    // 旧形状（vision / ctx）：读回能读的，其余留空由校验点名
                                    f.image = obj
                                        .get("vision")
                                        .and_then(|v| v.as_bool())
                                        .unwrap_or(false);
                                    f.context_window =
                                        obj.get("ctx").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                                }
                                f
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            form.endpoints.push(EndpointForm {
                id: p
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                name: p
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                protocol: p
                    .get("protocol")
                    .and_then(|v| v.as_str())
                    .unwrap_or("chat")
                    .to_string(),
                base_url: p
                    .get("base_url")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                api_key: p
                    .get("api_key")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                env_key: p
                    .get("env_key")
                    .and_then(|v| v.as_str())
                    .unwrap_or_default()
                    .to_string(),
                models,
                id_locked: true,
                raw: p.clone(),
            });
        }
    }
    if let Some(arr) = agent.get("mcp_servers").and_then(|v| v.as_array()) {
        form.mcp_servers = arr.iter().map(McpServerForm::from_json).collect();
    }
    form
}

/// 表单 → agent.config.write 的 JSON（只带表单管的这几节；key 的 ***打码值
/// 原样传回，daemon 端还原成旧值）。
///
/// 会退回的只有表达不出来的输入（MCP 的 KEY=VALUE 行）：静默丢内容比报错更
/// 难查，也丢不起
pub fn to_json(form: &ConfigFormState) -> Result<Value, String> {
    let endpoints: Vec<Value> = form
        .endpoints
        .iter()
        .map(|p| -> Result<Value, String> {
            let models: Vec<Value> = p
                .models
                .iter()
                .map(|m| {
                    // 能力五项一律写全：协议那边 serde 缺一项就报 missing field，
                    // 整块不写则装配时报「缺能力声明」——两种都是保存不下去
                    let (cost_in, cost_out) = m.cost()?;
                    let thinking_levels = m.levels()?;
                    let tool_updates = m.tool_update()?;
                    Ok(json!({
                        "id": m.id,
                        "capabilities": {
                            "context_window": m.context_window,
                            "max_output": m.max_output,
                            "input": { "text": true, "image": m.image },
                            "thinking_levels": thinking_levels,
                            "cost": {
                                "input_per_million": cost_in,
                                "output_per_million": cost_out,
                            },
                            "tool_updates": tool_updates,
                        },
                    }))
                })
                .collect::<Result<Vec<Value>, String>>()?;
            // 从原始对象出发，只覆盖表单管的字段：未展示的字段原样保留
            //（直接 json!({...}) 重建，等于把没展示的字段全删了）
            let mut obj = match &p.raw {
                Value::Object(m) => m.clone(),
                _ => serde_json::Map::new(),
            };
            obj.insert("id".into(), json!(p.id));
            obj.insert("name".into(), json!(p.name));
            obj.insert("protocol".into(), json!(p.protocol));
            obj.insert("base_url".into(), json!(p.base_url));
            obj.insert("api_key".into(), json!(p.api_key));
            obj.insert("env_key".into(), json!(p.env_key));
            obj.insert("models".into(), json!(models));
            Ok(Value::Object(obj))
        })
        .collect::<Result<Vec<Value>, String>>()?;
    let mcp_servers = form
        .mcp_servers
        .iter()
        .map(McpServerForm::to_json)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({
        "model": form.model,
        "endpoints": endpoints,
        "mcp_servers": mcp_servers,
    }))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::app::overlay::config_form::{ConfigFormState, FieldRow};
    use crate::tests::agent_config_json;

    /// 保存不能抹掉表单没展示的字段：打开一次 /config 按 s，wem.json 里手配的
    /// thinking / thinking_budget / max_tokens / temperature / http_headers
    /// 都要原样还在
    #[test]
    fn save_preserves_fields_the_form_does_not_show() {
        let agent = json!({
            "model": "m",
            "endpoints": [{
                "id": "p", "name": "P", "protocol": "chat", "base_url": "u",
                "api_key": "***1234", "env_key": "K", "models": ["m"],
                "thinking": "high",
                "thinking_budget": 2048,
                "max_tokens": 8192,
                "temperature": 0.3,
                "http_headers": {"X-A": "1", "X-Session": "${session_id}"},
                "env_http_headers": {"X-B": "ENV"}
            }]
        });
        let out = to_json(&from_json(&agent)).expect("表单里的输入都能表达");
        let p = &out["endpoints"][0];
        for key in [
            "thinking",
            "thinking_budget",
            "max_tokens",
            "temperature",
            "http_headers",
            "env_http_headers",
        ] {
            assert_eq!(
                p.get(key),
                agent["endpoints"][0].get(key),
                "{key} 被表单保存抹掉了"
            );
        }
        // 表单管的字段仍按表单写回
        assert_eq!(p["id"], "p");
        assert_eq!(p["api_key"], "***1234");
        // 模型一律写成带完整能力声明的对象（旧字符串形态读进来能力全空，保存
        // 时不能还原成字符串——那样 daemon 会报「缺能力声明」）
        assert_eq!(p["models"][0]["id"], "m");
        assert_eq!(
            p["models"][0]["capabilities"]["context_window"], 0,
            "能力没填就如实写 0，由保存前校验点名"
        );
    }

    #[test]
    fn json_roundtrip_preserves_form_fields() {
        let form = from_json(&agent_config_json());
        assert_eq!(form.endpoints.len(), 1);
        let p = &form.endpoints[0];
        assert_eq!(p.id, "deepseek");
        assert_eq!(p.protocol, "responses");
        assert_eq!(p.api_key, "***3456");
        assert_eq!(p.models.len(), 2);
        assert_eq!(p.models[1].context_window, 128000);
        assert_eq!(p.models[1].max_output, 16384);
        assert!(p.models[1].image);
        assert_eq!(p.models[1].thinking_levels, "low,high");
        assert_eq!(p.models[0].context_window, 128000);

        // 回转：能力五项写全（协议那边缺一项就 missing field）；打码 key 原样传回
        let out = to_json(&form).expect("表单里的输入都能表达");
        let ps = out["endpoints"].as_array().unwrap();
        assert_eq!(ps[0]["api_key"], json!("***3456"));
        let models = ps[0]["models"].as_array().unwrap();
        assert_eq!(
            models[1],
            json!({ "id": "mv", "capabilities": {
                "context_window": 128000, "max_output": 16384,
                "input": { "text": true, "image": true },
                "thinking_levels": ["low", "high"],
                "cost": { "input_per_million": 1.5, "output_per_million": 2.0 },
                "tool_updates": "none"
            } })
        );
        // 回转后再读回来，能力一项不丢
        let again = from_json(&out);
        assert_eq!(again.endpoints[0].models, form.endpoints[0].models);
    }

    /// 验收主路径：从空表单配出「端点 + 模型（含能力）」→ 校验通过 → 落盘形状
    /// 能被协议类型原样反序列化（daemon 那一关过得去，不再报缺能力声明）
    #[test]
    fn blank_form_fills_endpoint_and_model_then_saves() {
        let mut form = ConfigFormState::new();
        form.endpoints.push(EndpointForm {
            id: "glm".into(),
            name: "GLM".into(),
            protocol: "chat".into(),
            base_url: "https://open.bigmodel.cn/api/paas/v4".into(),
            api_key: String::new(),
            env_key: String::new(),
            models: vec![ModelForm::blank("glm-4")],
            id_locked: false,
            raw: Value::Null,
        });
        // 空白表单刚建出来时必须拦下，并指到 context_window 那一行
        let err = form.validate().expect_err("能力没填不许保存");
        assert_eq!(err.field, FieldRow::ModelCtx(0));
        // 就地填完五项（image 是开关，其余文本）
        let p = &mut form.endpoints[0];
        p.models[0].context_window = 200_000;
        p.models[0].max_output = 8_192;
        p.models[0].image = true;
        p.models[0].thinking_levels = "low,high".into();
        p.models[0].cost_in = "1.5".into();
        p.models[0].cost_out = "2".into();
        form.model = "glm/glm-4".into();
        form.validate().expect("能力齐了、选择串合法就该过");

        let out = to_json(&form).expect("表单里的输入都能表达");
        // 协议类型原样吃得下：五项缺任何一项 serde 都会报 missing field
        let endpoints: Vec<wem_protocol::settings::EndpointInfo> =
            serde_json::from_value(out["endpoints"].clone()).expect("端点形状要合协议");
        let caps = endpoints[0].models[0]
            .capabilities
            .as_ref()
            .expect("能力声明必须写出来");
        assert_eq!(
            (caps.context_window, caps.max_output, caps.input.image),
            (200_000, 8_192, true)
        );
        assert_eq!(
            caps.thinking_levels,
            vec![
                wem_protocol::settings::ThinkingLevelConfig::Low,
                wem_protocol::settings::ThinkingLevelConfig::High
            ]
        );
        assert_eq!(out["model"], json!("glm/glm-4"));
    }

    #[test]
    fn tool_updates_roundtrips_and_saves_explicitly() {
        let mut agent = agent_config_json();
        agent["endpoints"][0]["models"][0]["capabilities"]["tool_updates"] = json!("addition_only");
        let form = from_json(&agent);
        assert_eq!(form.endpoints[0].models[0].tool_updates, "addition_only");
        assert_eq!(form.endpoints[0].models[1].tool_updates, "none");
        let out = to_json(&form).expect("合法档位能保存");
        assert_eq!(
            out["endpoints"][0]["models"][0]["capabilities"]["tool_updates"],
            json!("addition_only"),
            "读回的档位保存时不能丢"
        );
        assert_eq!(
            out["endpoints"][0]["models"][1]["capabilities"]["tool_updates"],
            json!("none"),
            "默认档位显式写回"
        );
        let again = from_json(&out);
        assert_eq!(again.endpoints[0].models, form.endpoints[0].models);
    }
}
