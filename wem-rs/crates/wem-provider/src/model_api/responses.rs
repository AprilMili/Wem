//! OpenAI Responses API（/responses）客户端。
//!
//! deepseek 的 /responses 端点同样走这里。

use std::collections::{BTreeMap, HashMap};

use async_trait::async_trait;
use reqwest::Client;
use serde_json::{Value, json};

use wem_agent_core::model::ThinkingLevel;
use wem_agent_core::model::vocabulary::content::ContentBlock;
use wem_agent_core::model::vocabulary::role::Role;

use wem_agent_core::model::vocabulary::model_message::ModelMessage;
use wem_agent_core::model::vocabulary::usage::Usage;
use wem_agent_core::model::{
    GenerationEvent, GenerationEventStream, GenerationStream, ModelApi, ModelApiError, ToolDef,
    ToolUpdateSupport,
};

use crate::{EndpointConfig, normalize_model};

#[derive(Debug, Default)]
struct ToolProjection {
    top_level: Vec<ToolDef>,
    /// 每条消息的 (块序号, 要投影的 added)：块序号保证同消息多块也能对上
    additional: Vec<Vec<(usize, Vec<ToolDef>)>>,
}

pub struct OpenaiResponses {
    http: Client,
    config: EndpointConfig,
    /// HTTP headers 是否已含 Authorization —— 有则不再自动加 Bearer（Azure 等自定义鉴权）
    has_authorization_header: bool,
}

impl OpenaiResponses {
    pub fn new(cfg: EndpointConfig) -> Self {
        let has_authorization_header = cfg
            .http_headers
            .keys()
            .any(|k| k.eq_ignore_ascii_case("authorization"));
        let http = crate::http::shared_client().clone();
        Self {
            http,
            config: cfg,
            has_authorization_header,
        }
    }

    /// 加 Authorization Bearer（api_key 为空 / http_headers 已接管鉴权时不加）
    fn auth_req(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        let req = crate::http::apply_headers(
            req,
            &self.config.http_headers,
            self.config.prompt_cache_key.as_deref(),
        );
        if !self.has_authorization_header && !self.config.api_key.is_empty() {
            req.header("Authorization", format!("Bearer {}", self.config.api_key))
        } else {
            req
        }
    }

    /// 内部 AgentMessage → Responses API input 数组
    ///
    /// 关键约定：
    /// - system 作为 input 第一条
    /// - 思考链是独立顶层 item {"type":"reasoning", ...}，明文回传
    ///   （deepseek 官方支持；Codex 每轮回传，让模型延续上一轮思考）
    /// - 工具调用是独立顶层 item {"type":"function_call", ...}（无 role）
    /// - 工具结果是独立顶层 item {"type":"function_call_output", "call_id":..., ...}（无 role），
    ///   必须紧跟对应的 function_call（消息序列天然保证）；is_error 时 output 加 Error: 前缀
    ///   （Responses 协议无 is_error 字段，官方推荐在 output 里带错误标记）
    /// - 图片：input_image 只能挂在 user message 上，工具结果图片拆相邻 user 消息发
    ///   （function_call_output 的 output 是纯字符串，塞不进图）
    #[cfg(test)]
    fn convert_messages(
        system: &str,
        messages: &[ModelMessage],
        vision: bool,
        no_vision: &str,
    ) -> Vec<Value> {
        Self::build_input(system, messages, vision, no_vision, &[])
    }

    fn build_input(
        system: &str,
        messages: &[ModelMessage],
        vision: bool,
        no_vision: &str,
        additional: &[Vec<(usize, Vec<ToolDef>)>],
    ) -> Vec<Value> {
        let mut out = vec![json!({ "role": "system", "content": system })];
        for (msg_index, msg) in messages.iter().enumerate() {
            match msg.role {
                Role::System => {
                    // 已有顶层 system，额外的 system 消息也并入（不合并，保序）
                    if let Some(t) = msg.text_content() {
                        out.push(json!({ "role": "system", "content": t }));
                    }
                }
                Role::User => {
                    // 图片 user 消息延迟到本条消息的全部 function_call_output 之后
                    // flush——output 必须紧跟对应的 function_call（头注释的相邻不变量），
                    // 中间插 user 图片消息会破坏相邻性（多工具轮次必踩）
                    let mut deferred_images: Vec<Value> = Vec::new();
                    for (block_index, block) in msg.content.iter().enumerate() {
                        match block {
                            ContentBlock::Text { text } => {
                                out.push(json!({
                                    "role": "user",
                                    "content": [{ "type": "input_text", "text": text }],
                                }));
                            }
                            ContentBlock::Image { path, .. } => {
                                deferred_images
                                    .push(responses_image_message(path, vision, no_vision));
                            }
                            ContentBlock::ToolResult {
                                tool_use_id,
                                content,
                                is_error,
                                ..
                            } => {
                                // 文字子块拼进 output（纯字符串）；图片子块拆后续
                                // user 消息发（见函数头注释）
                                let mut text = content
                                    .iter()
                                    .filter_map(|b| match b {
                                        ContentBlock::Text { text } => Some(text.as_str()),
                                        _ => None,
                                    })
                                    .collect::<Vec<_>>()
                                    .join("");
                                if *is_error {
                                    text = format!("Error: {text}");
                                }
                                out.push(json!({
                                    "type": "function_call_output",
                                    "call_id": tool_use_id,
                                    "output": text,
                                }));
                                for sub in content {
                                    if let ContentBlock::Image { path, .. } = sub {
                                        deferred_images
                                            .push(responses_image_message(path, vision, no_vision));
                                    }
                                }
                            }
                            ContentBlock::ToolChange { .. } => {
                                let defs = additional
                                    .get(msg_index)
                                    .and_then(|per_message| {
                                        per_message.iter().find(|(index, _)| *index == block_index)
                                    })
                                    .map(|(_, defs)| defs.as_slice())
                                    .unwrap_or(&[]);
                                if !defs.is_empty() {
                                    out.push(json!({
                                        "type": "additional_tools",
                                        "role": "developer",
                                        "tools": Self::convert_tools(defs),
                                    }));
                                }
                            }
                            _ => {}
                        }
                    }
                    out.extend(deferred_images);
                }
                Role::Assistant => {
                    for block in &msg.content {
                        match block {
                            // 思考链 item 在正文/function_call 之前（模型输出顺序），
                            // 服务端归并到相邻 assistant 消息
                            ContentBlock::Thinking { text, .. } => {
                                out.push(json!({
                                    "type": "reasoning",
                                    "content": [{ "type": "reasoning_text", "text": text }],
                                }));
                            }
                            ContentBlock::Text { text } => {
                                out.push(json!({
                                    "role": "assistant",
                                    "content": [{ "type": "output_text", "text": text }],
                                }));
                            }
                            ContentBlock::ToolUse { id, name, input } => {
                                out.push(json!({
                                    "type": "function_call",
                                    "call_id": id,
                                    "name": name,
                                    "arguments": input.to_string(),
                                }));
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        out
    }

    /// 工具投影：None 档顶层恒为当前表；AdditionOnly 以最后一次移除/改定义
    /// 为重置点（更早的 ToolChange 不投影），从当前表反向剥掉重置点之后的
    /// 纯新增得到系列起始表；正向校验不通过（工具面与历史对不上）退化为
    /// 顶层=当前表、不投影
    fn project_tools(
        messages: &[ModelMessage],
        current: &[ToolDef],
        mode: ToolUpdateSupport,
    ) -> ToolProjection {
        let mut changes: Vec<(usize, usize, &[ToolDef], &[ToolDef])> = Vec::new();
        for (msg_index, msg) in messages.iter().enumerate() {
            for (block_index, block) in msg.content.iter().enumerate() {
                if let ContentBlock::ToolChange { added, removed } = block {
                    changes.push((msg_index, block_index, added, removed));
                }
            }
        }
        if mode != ToolUpdateSupport::AdditionOnly {
            return ToolProjection {
                top_level: current.to_vec(),
                additional: vec![Vec::new(); messages.len()],
            };
        }
        let start = changes
            .iter()
            .rposition(|(_, _, _, removed)| !removed.is_empty())
            .map(|index| index + 1)
            .unwrap_or(0);
        let projected = &changes[start..];

        let mut base = current.to_vec();
        for (_, _, added, _) in projected.iter().rev() {
            for def in *added {
                base.retain(|existing| existing.name != def.name);
            }
        }
        let mut rebuilt = base.clone();
        for (_, _, added, _) in projected {
            for def in *added {
                if let Some(existing) = rebuilt.iter_mut().find(|item| item.name == def.name) {
                    *existing = def.clone();
                } else {
                    rebuilt.push(def.clone());
                }
            }
        }
        let rebuilt_by_name: BTreeMap<String, ToolDef> = rebuilt
            .into_iter()
            .map(|def| (def.name.clone(), def))
            .collect();
        let current_by_name: BTreeMap<String, ToolDef> = current
            .iter()
            .map(|def| (def.name.clone(), def.clone()))
            .collect();
        if rebuilt_by_name != current_by_name {
            return ToolProjection {
                top_level: current.to_vec(),
                additional: vec![Vec::new(); messages.len()],
            };
        }

        let mut additional = vec![Vec::new(); messages.len()];
        for (msg_index, block_index, added, _) in projected {
            if !added.is_empty() {
                additional[*msg_index].push((*block_index, added.to_vec()));
            }
        }
        ToolProjection {
            top_level: base,
            additional,
        }
    }

    /// ToolDef → Responses API tools JSON（{type:function, name, description, parameters}）
    fn convert_tools(tools: &[ToolDef]) -> Vec<Value> {
        tools
            .iter()
            .map(super::tool_schema::responses_tool_schema)
            .collect()
    }

    /// endpoint：{base_url}/responses（deepseek 实测 /responses 与 /v1/responses 均有效）
    fn endpoint(&self) -> String {
        format!("{}/responses", self.config.base_url.trim_end_matches('/'))
    }

    async fn stream_responses(
        &self,
        system: &str,
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<GenerationEventStream, ModelApiError> {
        let selected_model = normalize_model(&self.config.model);
        let vision = self.config.vision_models.contains(&selected_model);
        let projection = Self::project_tools(messages, tools, self.config.tool_updates);

        let mut body = json!({
            "model": selected_model,
            "input": Self::build_input(
                system,
                messages,
                vision,
                self.config.no_vision(),
                &projection.additional,
            ),
            "temperature": self.config.temperature.filter(|temperature| *temperature > 0.0),
            // Responses API 的 token 上限字段（非 Chat 的 max_tokens）
            "max_output_tokens": self.config.max_tokens,
            "stream": true,
            // 允许一轮并行多个工具调用（与 chat_client 同一决定）：独立调用同轮
            // 发可以省掉每轮一次完整请求；deepseek 忽略此参数恒并行，累积端
            // 按 item_id 分槽本来就扛得住
            "parallel_tool_calls": true,
        });
        // 思考档位 → reasoning.effort。关着不发：effort 没有「关闭」这个值
        if self.config.thinking != ThinkingLevel::Off {
            body["reasoning"] = json!({ "effort": self.config.thinking.as_str() });
        }
        if !projection.top_level.is_empty() {
            body["tools"] = Value::Array(Self::convert_tools(&projection.top_level));
        }
        // 前缀缓存路由 key：同一会话的前缀才可能命中，由装配按 agent 填入
        if let Some(key) = &self.config.prompt_cache_key {
            body["prompt_cache_key"] = json!(key);
        }

        let resp = crate::http::send(
            self.auth_req(
                self.http
                    .post(self.endpoint())
                    .header("content-type", "application/json")
                    .json(&body),
            ),
        )
        .await?;

        let mut parser = ResponseStreamState::default();
        Ok(crate::http::sse_stream(resp, move |data| {
            parser.parse(data)
        }))
    }
}

/// user 消息与工具结果里的图片共用；物化失败降级为 input_text 文字提示。
fn responses_image_message(path: &str, vision: bool, no_vision: &str) -> Value {
    // 非 vision 模型发图会被 400，降级为文字占位
    if !vision {
        return json!({
            "role": "user",
            "content": [{ "type": "input_text", "text": no_vision }],
        });
    }
    match super::image::read_image_data(path, super::image::OPENAI_IMAGE_BASE64_LIMIT) {
        Ok(img) => json!({
            "role": "user",
            "content": [{
                "type": "input_image",
                "image_url": img.data_url(),
            }],
        }),
        Err(e) => json!({
            "role": "user",
            "content": [{
                "type": "input_text",
                "text": super::image::image_unavailable_text(path, &e),
            }],
        }),
    }
}

#[async_trait]
impl ModelApi for OpenaiResponses {
    async fn stream_generation(
        &self,
        system: &str,
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<GenerationStream, ModelApiError> {
        Ok(GenerationStream::new(
            self.stream_responses(system, messages, tools).await?,
        ))
    }

    async fn complete_generation(
        &self,
        system: &str,
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<String, ModelApiError> {
        let selected_model = normalize_model(&self.config.model);
        let vision = self.config.vision_models.contains(&selected_model);
        let projection = Self::project_tools(messages, tools, self.config.tool_updates);
        let mut body = json!({
            "model": selected_model,
            "input": Self::build_input(
                system,
                messages,
                vision,
                self.config.no_vision(),
                &projection.additional,
            ),
            "temperature": self.config.temperature.filter(|temperature| *temperature > 0.0),
            "max_output_tokens": self.config.max_tokens,
            "stream": false,
        });
        if !projection.top_level.is_empty() {
            body["tools"] = Value::Array(Self::convert_tools(&projection.top_level));
        }

        let resp = crate::http::send(
            self.auth_req(
                self.http
                    .post(self.endpoint())
                    .header("content-type", "application/json")
                    .json(&body),
            ),
        )
        .await?;
        let json: Value = resp
            .json()
            .await
            .map_err(|e| ModelApiError::Serialization(e.to_string()))?;
        Ok(json["output"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["content"].as_array())
                    .flatten()
                    .filter_map(|part| {
                        (part["type"].as_str() == Some("output_text"))
                            .then(|| part["text"].as_str())
                            .flatten()
                    })
                    .collect::<String>()
            })
            // 事件里没有 output_text 内容块：正文就是空的
            .unwrap_or_default())
    }
}

/// 一个 SSE data → GenerationEvent 列表。事件类型按下方 parse 的 match 逐条映射；
/// response.created / in_progress / content_part.* 之类忽略（deepseek 实测返回）。
#[derive(Default)]
struct ResponseStreamState {
    /// Responses 的 function_call 同时带 item.id 和 call_id：
    /// 参数增量使用前者，工具结果和上层事件使用后者。
    call_id_by_item: HashMap<String, String>,
}

impl ResponseStreamState {
    fn parse(&mut self, data: &str) -> Vec<Result<GenerationEvent, ModelApiError>> {
        let mut events: Vec<Result<GenerationEvent, ModelApiError>> = Vec::new();

        // [DONE] 尾巴：deepseek 的 Responses 流末尾会补一个（官方参考明说；OpenAI 官方没有）。
        // 它不携带信息，终端事件（completed/incomplete/failed）才是权威收尾——忽略即可
        if data.trim() == "[DONE]" {
            return events;
        }

        let json: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(e) => {
                events.push(Err(ModelApiError::StreamParse(format!(
                    "chunk parse failed: {e}"
                ))));
                return events;
            }
        };

        let kind = json["type"].as_str().unwrap_or("");
        match kind {
            // ── 思考链（deepseek 用 reasoning_text.delta；OpenAI 官方用 reasoning_summary_text.delta）──
            "response.reasoning_text.delta" | "response.reasoning_summary_text.delta" => {
                if let Some(delta) = json["delta"].as_str()
                    && !delta.is_empty()
                {
                    events.push(Ok(GenerationEvent::ThinkingDelta {
                        text: delta.to_string(),
                    }));
                }
            }
            // ── 正文 ──
            // 注意：正文增量在 delta 字段（OpenAI/DeepSeek Responses 协议统一如此，
            // 与 reasoning_text.delta 同构）——不能用 text，否则默认服务商无文本输出。
            "response.output_text.delta" => {
                if let Some(delta) = json["delta"].as_str()
                    && !delta.is_empty()
                {
                    events.push(Ok(GenerationEvent::TextDelta {
                        text: delta.to_string(),
                    }));
                }
            }
            // ── 工具调用开始：output_item.added 且 item.type=function_call ──
            "response.output_item.added" => {
                events.extend(self.begin_tool_call(&json["item"]));
            }
            // ── 工具参数增量（item_id 标识归属的 function_call，并行多调用靠它分槽）──
            "response.function_call_arguments.delta" => {
                if let Some(delta) = json["delta"].as_str()
                    && !delta.is_empty()
                {
                    events.push(self.tool_call_delta(&json, delta));
                }
            }
            // ── 工具调用结束：output_item.done 且 item.type=function_call ──
            "response.output_item.done" => {
                events.extend(self.finish_tool_call(&json["item"]));
            }
            // ── 响应完成（usage 在 response.usage）──
            "response.completed" => {
                events.push(Ok(GenerationEvent::Done {
                    usage: response_usage(&json),
                }));
                self.clear_calls();
            }
            // ── 响应被截断（max_output_tokens 等）：正常结束，避免循环挂起。
            //    incomplete 同样携带完整 response 对象（deepseek 官方文档），usage 照常解析 ──
            "response.incomplete" => {
                events.push(Ok(GenerationEvent::Done {
                    usage: response_usage(&json),
                }));
                self.clear_calls();
            }
            // ── 失败 ──
            "response.failed" => {
                let message = json["response"]["error"]["message"]
                    .as_str()
                    .unwrap_or("response.failed");
                events.push(Err(wem_agent_core::model::api_error(
                    0,
                    message.to_string(),
                )));
                self.clear_calls();
            }
            _ => {} // 忽略创建/进行中/内容块等事件
        }

        events
    }

    fn begin_tool_call(&mut self, item: &Value) -> Option<Result<GenerationEvent, ModelApiError>> {
        if item["type"].as_str() != Some("function_call") {
            return None;
        }

        let Some(item_id) = item["id"].as_str() else {
            return Some(Err(ModelApiError::StreamParse(
                "output_item.added missing function_call item id".to_string(),
            )));
        };
        let Some(call_id) = item["call_id"].as_str() else {
            return Some(Err(ModelApiError::StreamParse(
                "output_item.added missing function_call call_id".to_string(),
            )));
        };
        let Some(name) = item["name"].as_str() else {
            return Some(Err(ModelApiError::StreamParse(
                "output_item.added missing function_call name".to_string(),
            )));
        };

        self.call_id_by_item
            .insert(item_id.to_string(), call_id.to_string());
        Some(Ok(GenerationEvent::ToolCallBegin {
            id: call_id.to_string(),
            name: name.to_string(),
        }))
    }

    fn tool_call_delta(
        &self,
        event: &Value,
        delta: &str,
    ) -> Result<GenerationEvent, ModelApiError> {
        let item_id = event["item_id"].as_str().ok_or_else(|| {
            ModelApiError::StreamParse("function_call_arguments.delta missing item_id".to_string())
        })?;
        let call_id = self.call_id_by_item.get(item_id).ok_or_else(|| {
            ModelApiError::StreamParse(format!(
                "function_call_arguments.delta arrived before output_item.added for item {item_id}"
            ))
        })?;

        Ok(GenerationEvent::ToolCallDelta {
            id: call_id.clone(),
            args_json: delta.to_string(),
        })
    }

    fn finish_tool_call(&mut self, item: &Value) -> Option<Result<GenerationEvent, ModelApiError>> {
        if item["type"].as_str() != Some("function_call") {
            return None;
        }

        let Some(item_id) = item["id"].as_str() else {
            return Some(Err(ModelApiError::StreamParse(
                "output_item.done missing function_call item id".to_string(),
            )));
        };
        let mapped_call_id = self.call_id_by_item.remove(item_id);
        let Some(call_id) = item["call_id"]
            .as_str()
            .map(str::to_string)
            .or(mapped_call_id)
        else {
            return Some(Err(ModelApiError::StreamParse(format!(
                "output_item.done has no call_id for item {item_id}"
            ))));
        };

        Some(Ok(GenerationEvent::ToolCallEnd { id: call_id }))
    }

    fn clear_calls(&mut self) {
        self.call_id_by_item.clear();
    }
}

fn response_usage(event: &Value) -> Usage {
    let usage = &event["response"]["usage"];
    Usage {
        input_tokens: usage["input_tokens"].as_u64().unwrap_or(0) as u32,
        output_tokens: usage["output_tokens"].as_u64().unwrap_or(0) as u32,
        cached_input_tokens: usage["input_tokens_details"]["cached_tokens"]
            .as_u64()
            .unwrap_or(0) as u32,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{capture_request, request_body};

    fn parse(data: &str) -> Vec<Result<GenerationEvent, ModelApiError>> {
        ResponseStreamState::default().parse(data)
    }

    /// 关着不发 reasoning（effort 没有「关闭」这个值），开着发 reasoning.effort = 档位名
    #[tokio::test]
    async fn thinking_level_is_sent_as_reasoning_effort_unless_off() {
        const REPLY: &str =
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{}}}\n\n";
        for (level, effort) in [
            (ThinkingLevel::Off, None),
            (ThinkingLevel::Low, Some("low")),
            (ThinkingLevel::Medium, Some("medium")),
            (ThinkingLevel::High, Some("high")),
        ] {
            let (base_url, server) = capture_request(REPLY).await;
            let config = EndpointConfig {
                base_url,
                no_vision_text: Some("<no-vision>".into()),
                ..EndpointConfig::default()
            }
            .for_turn("test-model".into(), None, level);
            let stream = OpenaiResponses::new(config)
                .stream_generation("sys", &[], &[])
                .await
                .expect("建流");
            stream.finish().await.expect("流读到尾");

            let body = request_body(&server.await.expect("假服务端收到请求"));
            match effort {
                Some(effort) => {
                    assert_eq!(body["reasoning"], json!({ "effort": effort }), "{level:?}")
                }
                None => assert!(
                    body.get("reasoning").is_none(),
                    "关着不发 reasoning：{body}"
                ),
            }
        }
    }

    #[test]
    fn convert_user_and_system() {
        let system = "sys";
        let msgs = vec![ModelMessage::user("你好")];
        let input = OpenaiResponses::convert_messages(system, &msgs, false, "<no-vision>");
        assert_eq!(input[0], json!({ "role": "system", "content": "sys" }));
        assert_eq!(
            input[1],
            json!({ "role": "user", "content": [{ "type": "input_text", "text": "你好" }] })
        );
    }

    #[test]
    fn convert_tool_call_and_result() {
        // assistant 的工具调用 + 下一条 user 的工具结果
        let msgs = vec![
            ModelMessage {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "call_01".into(),
                    name: "get_weather".into(),
                    input: json!({ "city": "Beijing" }),
                }],
            },
            ModelMessage::tool_result("call_01", "sunny", false),
        ];
        let input = OpenaiResponses::convert_messages("sys", &msgs, false, "<no-vision>");
        assert_eq!(
            input[1],
            json!({
                "type": "function_call",
                "call_id": "call_01",
                "name": "get_weather",
                "arguments": r#"{"city":"Beijing"}"#,
            })
        );
        assert_eq!(
            input[2],
            json!({ "type": "function_call_output", "call_id": "call_01", "output": "sunny" })
        );
    }

    #[test]
    fn convert_error_result_prefixes_error() {
        let msgs = vec![ModelMessage::tool_result("call_02", "boom", true)];
        let input = OpenaiResponses::convert_messages("sys", &msgs, false, "<no-vision>");
        assert_eq!(
            input[1]["output"],
            Value::String("Error: boom".into()),
            "is_error 结果需带 Error 前缀（Responses 协议无 is_error 字段）"
        );
    }

    #[test]
    fn parse_reasoning_delta() {
        let data = r#"{"type":"response.reasoning_text.delta","delta":"思考中","item_id":"x"}"#;
        let events = parse(data);
        assert!(matches!(
            events[0],
            Ok(GenerationEvent::ThinkingDelta { .. })
        ));
    }

    #[test]
    fn parse_text_delta() {
        // 正文增量在 delta 字段（OpenAI/DeepSeek 协议），不在 text
        let data = r#"{"type":"response.output_text.delta","delta":"hello","item_id":"x"}"#;
        let events = parse(data);
        assert!(matches!(&events[0], Ok(GenerationEvent::TextDelta { text }) if text == "hello"));
    }

    #[test]
    fn parse_text_delta_ignores_wrong_field() {
        // 用 text 字段应解析不到正文
        let data = r#"{"type":"response.output_text.delta","text":"nope","item_id":"x"}"#;
        let events = parse(data);
        assert!(events.is_empty(), "错误字段不应产生 TextDelta: {events:?}");
    }

    #[test]
    fn parse_function_call_added_and_done() {
        let added = r#"{"type":"response.output_item.added","item":{"id":"fc_1","type":"function_call","call_id":"call_00_abc","name":"get_weather","arguments":""}}"#;
        let mut parser = ResponseStreamState::default();
        let events = parser.parse(added);
        assert!(
            matches!(&events[0], Ok(GenerationEvent::ToolCallBegin { id, name })
            if id.as_str() == "call_00_abc" && name.as_str() == "get_weather")
        );

        let done = r#"{"type":"response.output_item.done","item":{"id":"fc_1","type":"function_call","call_id":"call_00_abc","name":"get_weather","arguments":"{}"}}"#;
        let events = parser.parse(done);
        assert!(
            matches!(&events[0], Ok(GenerationEvent::ToolCallEnd { id }) if id.as_str() == "call_00_abc")
        );
    }

    #[test]
    fn parse_args_delta() {
        let mut parser = ResponseStreamState::default();
        parser.parse(
            r#"{"type":"response.output_item.added","item":{"id":"fc_1","type":"function_call","call_id":"call_abc","name":"get_weather","arguments":""}}"#,
        );
        let data = r#"{"type":"response.function_call_arguments.delta","delta":"{\"city\":","item_id":"fc_1"}"#;
        let events = parser.parse(data);
        assert!(
            matches!(&events[0], Ok(GenerationEvent::ToolCallDelta { id, args_json })
            if id == "call_abc" && args_json.as_str() == r#"{"city":"#)
        );
    }

    #[test]
    fn parse_completed_usage() {
        let data = r#"{"type":"response.completed","response":{"usage":{"input_tokens":100,"output_tokens":50,"total_tokens":150,"input_tokens_details":{"cached_tokens":60}}}}"#;
        let events = parse(data);
        assert!(matches!(&events[0], Ok(GenerationEvent::Done { usage })
            if usage.input_tokens == 100
                && usage.output_tokens == 50
                && usage.cached_input_tokens == 60));
    }

    #[test]
    fn parse_incomplete_usage() {
        // incomplete（max_output_tokens 截断）同样带 usage（deepseek 官方文档）
        let data = r#"{"type":"response.incomplete","response":{"usage":{"input_tokens":80,"output_tokens":40}}}"#;
        let events = parse(data);
        assert!(matches!(&events[0], Ok(GenerationEvent::Done { usage })
            if usage.input_tokens == 80 && usage.output_tokens == 40));
    }

    #[test]
    fn parse_args_delta_routes_by_item_id() {
        // 并行多调用：arguments.delta 靠 item_id 标识归属（deepseek 恒并行场景）
        let mut parser = ResponseStreamState::default();
        parser.parse(
            r#"{"type":"response.output_item.added","item":{"id":"fc_1","type":"function_call","call_id":"call_a","name":"one","arguments":""}}"#,
        );
        parser.parse(
            r#"{"type":"response.output_item.added","item":{"id":"fc_2","type":"function_call","call_id":"call_b","name":"two","arguments":""}}"#,
        );
        let data =
            r#"{"type":"response.function_call_arguments.delta","item_id":"fc_2","delta":"{\"pa"}"#;
        let events = parser.parse(data);
        assert!(
            matches!(&events[0], Ok(GenerationEvent::ToolCallDelta { id, args_json })
            if id == "call_b" && args_json == "{\"pa")
        );
    }

    #[test]
    fn parse_function_call_done_falls_back_to_item_mapping() {
        let mut parser = ResponseStreamState::default();
        parser.parse(
            r#"{"type":"response.output_item.added","item":{"id":"fc_1","type":"function_call","call_id":"call_a","name":"one","arguments":""}}"#,
        );

        let events = parser.parse(
            r#"{"type":"response.output_item.done","item":{"id":"fc_1","type":"function_call","name":"one","arguments":"{}"}}"#,
        );
        assert!(matches!(&events[0], Ok(GenerationEvent::ToolCallEnd { id }) if id == "call_a"));
    }

    #[test]
    fn parse_args_delta_before_added_is_protocol_error() {
        let mut parser = ResponseStreamState::default();
        let events = parser.parse(
            r#"{"type":"response.function_call_arguments.delta","item_id":"fc_missing","delta":"{}"}"#,
        );
        assert!(matches!(
            events.as_slice(),
            [Err(ModelApiError::StreamParse(message))]
                if message.contains("arrived before output_item.added")
        ));
    }

    #[test]
    fn terminal_response_clears_call_mappings() {
        let mut parser = ResponseStreamState::default();
        parser.parse(
            r#"{"type":"response.output_item.added","item":{"id":"fc_1","type":"function_call","call_id":"call_a","name":"one","arguments":""}}"#,
        );
        parser.parse(r#"{"type":"response.completed","response":{"usage":{}}}"#);

        let events = parser.parse(
            r#"{"type":"response.function_call_arguments.delta","item_id":"fc_1","delta":"{}"}"#,
        );
        assert!(matches!(
            events.as_slice(),
            [Err(ModelApiError::StreamParse(message))] if message.contains("arrived before")
        ));
    }

    #[test]
    fn convert_thinking_to_reasoning_item() {
        // 思考链 → 独立 reasoning item 明文回传（deepseek 支持，Codex 同款格式）
        let msgs = vec![ModelMessage {
            role: Role::Assistant,
            content: vec![
                ContentBlock::Thinking {
                    text: "需要先读文件".into(),
                    signature: None,
                },
                ContentBlock::ToolUse {
                    id: "call_1".into(),
                    name: "read_file".into(),
                    input: serde_json::json!({"path":"a.rs"}),
                },
            ],
        }];
        let out = OpenaiResponses::convert_messages("sys", &msgs, false, "<no-vision>");
        assert_eq!(out[1]["type"], "reasoning");
        assert_eq!(out[1]["content"][0]["type"], "reasoning_text");
        assert_eq!(out[1]["content"][0]["text"], "需要先读文件");
        assert_eq!(out[2]["type"], "function_call");
    }

    #[test]
    fn parse_failed() {
        let data = r#"{"type":"response.failed","response":{"error":{"message":"boom"}}}"#;
        let events = parse(data);
        assert!(matches!(events[0], Err(ModelApiError::Api { .. })));
    }

    #[test]
    fn parse_done_marker_ignored() {
        // deepseek 的 Responses 流末尾带 data: [DONE]（OpenAI 官方没有），应静默忽略
        let events = parse("[DONE]");
        assert!(events.is_empty(), "[DONE] 应被忽略: {events:?}");
    }

    #[test]
    fn parse_ignores_meta_events() {
        for data in [
            r#"{"type":"response.created","response":{}}"#,
            r#"{"type":"response.in_progress"}"#,
            r#"{"type":"response.content_part.added"}"#,
        ] {
            let events = parse(data);
            assert!(events.is_empty(), "meta 事件应被忽略: {data}");
        }
    }
    #[test]
    fn image_message_vision_on_off() {
        let (_dir, path) = crate::tests::write_test_png("wem_test_responses.png");
        let msgs = vec![ModelMessage {
            role: Role::User,
            content: vec![ContentBlock::Image {
                path: path.clone(),
                width: None,
                height: None,
            }],
        }];
        // vision=true：input_image（data URL）
        let on = OpenaiResponses::convert_messages("sys", &msgs, true, "<no-vision>");
        assert_eq!(on[1]["content"][0]["type"], "input_image");
        assert!(
            on[1]["content"][0]["image_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        // vision=false：降级 input_text
        let off = OpenaiResponses::convert_messages("sys", &msgs, false, "<no-vision>");
        assert_eq!(off[1]["content"][0]["type"], "input_text");
        assert!(
            off[1]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("no-vision")
        );
    }

    #[test]
    fn tool_result_image_split_to_user_message() {
        // 工具结果图片：output 只装文字，图拆相邻 user 消息（function_call_output 塞不进图）
        let (_dir, path) = crate::tests::write_test_png("wem_test_responses_tool.png");
        let msgs = vec![ModelMessage::tool_result_blocks(
            "call_1",
            vec![
                ContentBlock::Text {
                    text: "shot ok".into(),
                },
                ContentBlock::Image {
                    path: path.clone(),
                    width: None,
                    height: None,
                },
            ],
            false,
        )];
        let out = OpenaiResponses::convert_messages("sys", &msgs, true, "<no-vision>");
        assert_eq!(out[1]["type"], "function_call_output");
        assert_eq!(out[1]["output"].as_str().unwrap(), "shot ok");
        assert_eq!(out[2]["content"][0]["type"], "input_image");
    }

    #[test]
    fn multi_tool_round_images_flush_after_all_outputs() {
        // 同一轮双工具结果，第一个带图：图片 user 消息必须在全部
        // function_call_output 之后（output 要紧跟对应的 function_call）
        let (_dir, path) = crate::tests::write_test_png("wem_test_resp_multi.png");
        let msgs = vec![ModelMessage {
            role: Role::User,
            content: vec![
                ContentBlock::ToolResult {
                    tool_use_id: "call_a".into(),
                    content: vec![
                        ContentBlock::Text {
                            text: "shot".into(),
                        },
                        ContentBlock::Image {
                            path,
                            width: None,
                            height: None,
                        },
                    ],
                    is_error: false,
                    artifact: None,
                    task_id: None,
                    tags: Vec::new(),
                },
                ContentBlock::ToolResult {
                    tool_use_id: "call_b".into(),
                    content: vec![ContentBlock::Text {
                        text: "plain".into(),
                    }],
                    is_error: false,
                    artifact: None,
                    task_id: None,
                    tags: Vec::new(),
                },
            ],
        }];
        let out = OpenaiResponses::convert_messages("sys", &msgs, true, "<no-vision>");
        assert_eq!(out[1]["type"], "function_call_output");
        assert_eq!(out[1]["call_id"], "call_a");
        assert_eq!(out[2]["type"], "function_call_output");
        assert_eq!(out[2]["call_id"], "call_b");
        assert_eq!(out[3]["content"][0]["type"], "input_image");
    }

    fn def(name: &str, description: &str) -> ToolDef {
        ToolDef {
            name: name.into(),
            description: description.into(),
            input_schema: json!({ "type": "object" }),
        }
    }

    fn change_message(added: Vec<ToolDef>, removed: Vec<ToolDef>) -> ModelMessage {
        ModelMessage {
            role: Role::User,
            content: vec![
                ContentBlock::Text {
                    text: "工具变化".into(),
                },
                ContentBlock::ToolChange { added, removed },
            ],
        }
    }

    #[test]
    fn addition_only_projects_added_tools_and_keeps_series_start_top_level() {
        let base = def("base", "原有工具");
        let added = def("grep", "搜索");
        let messages = vec![
            ModelMessage::user("hi"),
            change_message(vec![added.clone()], vec![]),
        ];
        let projection = OpenaiResponses::project_tools(
            &messages,
            &[base.clone(), added.clone()],
            ToolUpdateSupport::AdditionOnly,
        );
        assert_eq!(projection.top_level, vec![base.clone()]);
        assert_eq!(projection.additional[1], vec![(1, vec![added.clone()])]);

        let input = OpenaiResponses::build_input(
            "sys",
            &messages,
            false,
            "<no-vision>",
            &projection.additional,
        );
        assert_eq!(
            input[2],
            json!({ "role": "user", "content": [{ "type": "input_text", "text": "工具变化" }] }),
            "Text 投影在前"
        );
        assert_eq!(
            input[3],
            json!({
                "type": "additional_tools",
                "role": "developer",
                "tools": [{
                    "type": "function",
                    "name": "grep",
                    "description": "搜索",
                    "parameters": { "type": "object" },
                }],
            }),
            "additional_tools 项跟在同一消息的文本之后"
        );
    }

    /// 顶层保留当前表的名字顺序；新增工具名字排在已有工具之前也不影响正向校验
    #[test]
    fn addition_only_reconciles_regardless_of_name_order() {
        let a = def("a", "新增但排在前面");
        let base = def("base", "原有");
        let messages = vec![change_message(vec![a.clone()], vec![])];
        let projection = OpenaiResponses::project_tools(
            &messages,
            &[a.clone(), base.clone()],
            ToolUpdateSupport::AdditionOnly,
        );
        assert_eq!(projection.top_level, vec![base]);
        assert_eq!(projection.additional[0], vec![(1, vec![a])]);
    }

    #[test]
    fn addition_only_rebases_at_last_removal_and_still_projects_later_additions() {
        let a = def("a", "旧");
        let b = def("b", "b");
        let c = def("c", "c");
        let messages = vec![
            change_message(vec![b.clone()], vec![]),
            change_message(vec![], vec![a.clone()]),
            change_message(vec![c.clone()], vec![]),
        ];
        // 起始 {a} → 加 b → 移除 a → 加 c = 当前 {b, c}
        let projection = OpenaiResponses::project_tools(
            &messages,
            &[b.clone(), c.clone()],
            ToolUpdateSupport::AdditionOnly,
        );
        assert_eq!(
            projection.top_level,
            vec![b.clone()],
            "顶层是重置点（移除 a）时的表，后来的新增仍投影"
        );
        assert!(projection.additional[0].is_empty(), "重置点之前不投影");
        assert!(projection.additional[1].is_empty(), "重置块本身不投影");
        assert_eq!(projection.additional[2], vec![(1, vec![c])]);
    }

    #[test]
    fn addition_only_rebuilds_baseline_on_definition_change() {
        let old = def("read_file", "旧说明");
        let new = def("read_file", "新说明");
        let messages = vec![change_message(vec![new.clone()], vec![old.clone()])];
        let projection = OpenaiResponses::project_tools(
            &messages,
            &[new.clone()],
            ToolUpdateSupport::AdditionOnly,
        );
        assert_eq!(projection.top_level, vec![new.clone()]);
        assert!(
            projection.additional[0].is_empty(),
            "改定义重建基线、不投影"
        );
        assert_ne!(projection.top_level, vec![old]);
    }

    #[test]
    fn addition_only_without_changes_keeps_current_tools_and_none_ignores_history() {
        let a = def("a", "a");
        let added = def("b", "b");
        let messages = vec![ModelMessage::user("hi")];
        let projection = OpenaiResponses::project_tools(
            &messages,
            &[a.clone()],
            ToolUpdateSupport::AdditionOnly,
        );
        assert_eq!(projection.top_level, vec![a.clone()]);
        assert!(projection.additional[0].is_empty());

        let changed = vec![change_message(vec![added.clone()], vec![])];
        let none = OpenaiResponses::project_tools(&changed, &[a.clone()], ToolUpdateSupport::None);
        assert_eq!(none.top_level, vec![a.clone()]);
        assert!(none.additional[0].is_empty(), "None 档不看历史 ToolChange");
        let input =
            OpenaiResponses::build_input("sys", &changed, false, "<no-vision>", &none.additional);
        assert_eq!(
            input.len(),
            2,
            "只多一条 Text，不发 additional_tools: {input:?}"
        );
        assert_eq!(input[1]["content"][0]["text"], "工具变化");
        assert!(input.iter().all(|item| item["type"] != "additional_tools"));
    }

    #[test]
    fn addition_only_falls_back_to_current_when_history_does_not_reconcile() {
        let a = def("a", "a");
        let missing = def("missing", "当前表里没有它");
        let messages = vec![change_message(vec![missing.clone()], vec![])];
        let projection = OpenaiResponses::project_tools(
            &messages,
            &[a.clone()],
            ToolUpdateSupport::AdditionOnly,
        );
        assert_eq!(
            projection.top_level,
            vec![a.clone()],
            "校验失败退回顶层=当前表"
        );
        assert!(projection.additional[0].is_empty());
    }

    #[tokio::test]
    async fn addition_only_request_body_uses_series_start_tools_and_additional_tools() {
        const REPLY: &str =
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{}}}\n\n";
        let (base_url, server) = capture_request(REPLY).await;
        let config = EndpointConfig {
            base_url,
            no_vision_text: Some("<no-vision>".into()),
            tool_updates: ToolUpdateSupport::AdditionOnly,
            ..EndpointConfig::default()
        };
        let base = def("base", "原有工具");
        let added = def("grep", "搜索");
        let messages = vec![
            ModelMessage::user("hi"),
            change_message(vec![added.clone()], vec![]),
        ];
        let stream = OpenaiResponses::new(config)
            .stream_generation("sys", &messages, &[base.clone(), added])
            .await
            .expect("建流");
        stream.finish().await.expect("流读到尾");

        let body = request_body(&server.await.expect("假服务端收到请求"));
        assert_eq!(
            body["tools"],
            json!([{
                "type": "function",
                "name": "base",
                "description": "原有工具",
                "parameters": { "type": "object" },
            }]),
            "顶层 tools 是系列起始表"
        );
        let input = body["input"].as_array().expect("input 是数组");
        let additional = input
            .iter()
            .find(|item| item["type"] == "additional_tools")
            .expect("输入里要有 additional_tools 项");
        assert_eq!(additional["role"], "developer");
        assert_eq!(additional["tools"][0]["name"], "grep");
    }

    #[tokio::test]
    async fn complete_generation_shares_the_tool_projection() {
        const REPLY: &str = r#"{"output":[{"content":[{"type":"output_text","text":"ok"}]}]}"#;
        let (base_url, server) = capture_request(REPLY).await;
        let config = EndpointConfig {
            base_url,
            no_vision_text: Some("<no-vision>".into()),
            tool_updates: ToolUpdateSupport::AdditionOnly,
            ..EndpointConfig::default()
        };
        let base = def("base", "原有工具");
        let added = def("grep", "搜索");
        let messages = vec![
            ModelMessage::user("hi"),
            change_message(vec![added.clone()], vec![]),
        ];
        let text = OpenaiResponses::new(config)
            .complete_generation("sys", &messages, &[base, added])
            .await
            .expect("非流式调用");
        assert_eq!(text, "ok");
        let body = request_body(&server.await.expect("假服务端收到请求"));
        assert_eq!(body["tools"][0]["name"], "base");
        assert!(
            body["input"]
                .as_array()
                .expect("input 是数组")
                .iter()
                .any(|item| item["type"] == "additional_tools")
        );
    }

    /// 请求体的移除 / 改定义 / 无变化三种情况：顶层重建为对应表，输入里不再投影
    /// additional_tools
    #[tokio::test]
    async fn addition_only_request_body_rebuilds_on_removal_and_definition_change() {
        const REPLY: &str =
            "data: {\"type\":\"response.completed\",\"response\":{\"usage\":{}}}\n\n";
        let base = def("base", "原有");
        let grep = def("grep", "搜索");
        let old_read = def("read_file", "旧说明");
        let new_read = def("read_file", "新说明");
        let cases: Vec<(&str, Vec<ModelMessage>, Vec<ToolDef>, Vec<&str>)> = vec![
            (
                "removal",
                vec![
                    change_message(vec![grep.clone()], vec![]),
                    change_message(vec![], vec![grep.clone()]),
                ],
                vec![base.clone()],
                vec!["base"],
            ),
            (
                "definition change",
                vec![change_message(
                    vec![new_read.clone()],
                    vec![old_read.clone()],
                )],
                vec![new_read.clone()],
                vec!["read_file"],
            ),
            (
                "unchanged",
                vec![ModelMessage::user("hi")],
                vec![base.clone()],
                vec!["base"],
            ),
        ];
        for (label, messages, current, expected_names) in cases {
            let (base_url, server) = capture_request(REPLY).await;
            let config = EndpointConfig {
                base_url,
                no_vision_text: Some("<no-vision>".into()),
                tool_updates: ToolUpdateSupport::AdditionOnly,
                ..EndpointConfig::default()
            };
            let stream = OpenaiResponses::new(config)
                .stream_generation("sys", &messages, &current)
                .await
                .expect("建流");
            stream.finish().await.expect("流读到尾");
            let body = request_body(&server.await.expect("假服务端收到请求"));
            let names: Vec<&str> = body["tools"]
                .as_array()
                .expect("顶层 tools 非空")
                .iter()
                .filter_map(|tool| tool["name"].as_str())
                .collect();
            assert_eq!(names, expected_names, "{label}: {body}");
            assert!(
                !body["input"]
                    .as_array()
                    .expect("input 是数组")
                    .iter()
                    .any(|item| item["type"] == "additional_tools"),
                "{label}: 重建后不该再投影 additional_tools: {body}"
            );
        }
    }
}
