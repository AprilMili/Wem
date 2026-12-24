//! OpenAI Chat Completions 兼容协议客户端（手动 reqwest + SSE）。
//!
//! 手动 SSE 解析（而非 SDK 强类型 delta），从而能拿到 reasoning_content
//! （GLM/DeepSeek/Kimi 的思考链）、cache 命中等任意字段——delta 是 serde_json::Value，
//! 任意字段都能解析。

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
};

use crate::{EndpointConfig, normalize_model};

/// Chat 兼容端点思考链的字段名候选，按序探测：deepseek/glm/kimi/qwen3 用
/// `reasoning_content`，少数兼容端点用 `reasoning` 或 `reasoning_text`。
/// 首个出现非空值的字段被记住，回传也用它——字段名是端点的属性，不进消息模型
const CHAT_THINKING_FIELDS: [&str; 3] = ["reasoning_content", "reasoning", "reasoning_text"];
const DEFAULT_CHAT_THINKING_FIELD: &str = "reasoning_content";

pub struct OpenaiCompletions {
    http: Client,
    config: EndpointConfig,
    /// HTTP headers 是否已含 Authorization —— 有则不再自动加 Bearer（Azure 等自定义鉴权）
    has_authorization_header: bool,
    /// 本端点实际用的思考字段名：首个带非空思考的 delta 定下它，回传沿用
    thinking_field: std::sync::Arc<std::sync::Mutex<&'static str>>,
}

impl OpenaiCompletions {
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
            thinking_field: std::sync::Arc::new(std::sync::Mutex::new(DEFAULT_CHAT_THINKING_FIELD)),
        }
    }

    /// 给请求加 Authorization Bearer，除非：
    /// - api_key 为空（ollama/vLLM 这类本地服务商不需要 key，发空 Bearer 会被严格网关 401）
    /// - http_headers 已含 Authorization（用户接管鉴权，避免同名 header 冲突）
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

    /// 内部 AgentMessage → OpenAI Chat messages JSON
    ///
    /// OpenAI 约定：system 作为 messages 第一条；tool 结果用 role="tool"；
    /// assistant 工具调用用 tool_calls 数组；思考链按端点实际用的字段名回传到
    /// assistant 消息顶层字段（工具轮不回传会被 400，见 content 模块头注释）。
    fn convert_messages(
        system: &str,
        messages: &[ModelMessage],
        vision: bool,
        no_vision: &str,
        thinking_field: &str,
    ) -> Vec<Value> {
        let mut out = vec![json!({ "role": "system", "content": system })];
        for msg in messages {
            match msg.role {
                Role::System => {
                    if let Some(t) = msg.text_content() {
                        out.push(json!({ "role": "system", "content": t }));
                    }
                }
                Role::User => {
                    // 图片 user 消息延迟到本条消息的全部 tool 消息之后 flush——
                    // OpenAI 严格要求 assistant(tool_calls) 后紧跟全部 tool 消息，
                    // 中间插 user 图片消息会被 400（多工具轮次必踩）
                    let mut deferred_images: Vec<Value> = Vec::new();
                    for block in &msg.content {
                        match block {
                            ContentBlock::Text { text } => {
                                out.push(json!({ "role": "user", "content": text }));
                            }
                            ContentBlock::Image { path, .. } => {
                                deferred_images.push(chat_image_message(path, vision, no_vision));
                            }
                            ContentBlock::ToolResult {
                                tool_use_id,
                                content,
                                ..
                            } => {
                                // 文字子块拼进 role:tool 的 content（保持字符串形态——
                                // 兼容端点对 tool 消息的 content 数组支持面不明）；
                                // 图片子块拆后续 user 消息发（user 的 image_url 是
                                // 老能力，所有多模态 Chat 模型都认）
                                let text = content
                                    .iter()
                                    .filter_map(|b| match b {
                                        ContentBlock::Text { text } => Some(text.as_str()),
                                        _ => None,
                                    })
                                    .collect::<Vec<_>>()
                                    .join("");
                                out.push(json!({
                                    "role": "tool",
                                    "tool_call_id": tool_use_id,
                                    "content": text,
                                }));
                                for sub in content {
                                    if let ContentBlock::Image { path, .. } = sub {
                                        deferred_images
                                            .push(chat_image_message(path, vision, no_vision));
                                    }
                                }
                            }
                            // Chat 这一版是 None 档：工具表变化只留同消息的 Text 提醒，
                            // 声明面仍按当前表发，不把 ToolChange 变成非法块
                            ContentBlock::ToolChange { .. } => {}
                            _ => {}
                        }
                    }
                    out.extend(deferred_images);
                }
                Role::Assistant => {
                    let has_tool = msg
                        .content
                        .iter()
                        .any(|b| matches!(b, ContentBlock::ToolUse { .. }));
                    // 思考链回传（deepseek 官方规矩，见 content 模块头注释）
                    let thinking_text: String = msg
                        .content
                        .iter()
                        .filter_map(|b| match b {
                            ContentBlock::Thinking { text, .. } => Some(text.as_str()),
                            _ => None,
                        })
                        .collect::<Vec<_>>()
                        .join("");
                    let thinking_kv =
                        (!thinking_text.is_empty()).then(|| (thinking_field, json!(thinking_text)));
                    if has_tool {
                        let mut text_parts: Vec<&str> = Vec::new();
                        let mut tool_calls: Vec<Value> = Vec::new();
                        for block in &msg.content {
                            match block {
                                ContentBlock::Text { text } => text_parts.push(text.as_str()),
                                ContentBlock::ToolUse { id, name, input } => {
                                    tool_calls.push(json!({
                                        "id": id,
                                        "type": "function",
                                        "function": { "name": name, "arguments": input.to_string() }
                                    }));
                                }
                                _ => {}
                            }
                        }
                        let mut obj = json!({
                            "role": "assistant",
                            "content": if text_parts.is_empty() { Value::Null } else { Value::String(text_parts.join("")) },
                            "tool_calls": tool_calls,
                        });
                        if let Some((k, v)) = thinking_kv {
                            obj[k] = v;
                        }
                        out.push(obj);
                    } else if let Some(t) = msg.text_content() {
                        let mut obj = json!({ "role": "assistant", "content": t });
                        if let Some((k, v)) = thinking_kv {
                            obj[k] = v;
                        }
                        out.push(obj);
                    } else if let Some((k, v)) = thinking_kv {
                        // 纯思考轮（无正文无工具，流被截断时出现）：思考链照样回传，
                        // 断在中间的思考链会让后续工具轮的回传校验失败
                        let mut obj = json!({ "role": "assistant", "content": Value::Null });
                        obj[k] = v;
                        out.push(obj);
                    }
                }
            }
        }
        out
    }

    fn convert_tools(tools: &[ToolDef]) -> Vec<Value> {
        tools
            .iter()
            .map(super::tool_schema::chat_tool_schema)
            .collect()
    }

    fn endpoint(&self) -> String {
        let base = self.config.base_url.trim_end_matches('/');
        format!("{}/chat/completions", base)
    }

    async fn stream_chat(
        &self,
        system: &str,
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<GenerationEventStream, ModelApiError> {
        let selected_model = normalize_model(&self.config.model);
        let vision = self.config.vision_models.contains(&selected_model);
        let thinking_field = *self.thinking_field.lock().expect("thinking_field 未被毒化");

        // 同时发 max_tokens（glm/deepseek/kimi 等）与 max_completion_tokens（OpenAI o1/o3 系列只认后者）；
        // 严格忽略未知字段的服务商会各取所需，互不冲突
        let mut body = json!({
            "model": selected_model,
            "messages": Self::convert_messages(
                system,
                messages,
                vision,
                self.config.no_vision(),
                thinking_field,
            ),
            "temperature": self.config.temperature.filter(|temperature| *temperature > 0.0),
            "max_tokens": self.config.max_tokens,
            "max_completion_tokens": self.config.max_tokens,
            "stream": true,
            // 末尾返回 usage（状态栏 token 统计必需）；glm/deepseek/OpenAI 均支持。
            // 极少数不支持 stream_options 的服务商（部分旧版 vLLM）需后续 capability 驱动降级。
            "stream_options": { "include_usage": true },
            // 允许一轮并行多个工具调用：执行层对 concurrency-safe 的调用本就
            // 并批跑（buffer_unordered），system prompt 也指示「独立调用同轮发」。
            // 写 false 会把 glm/kimi 这类真听话的服务商 掐成串行——每次
            // 多一轮完整请求；deepseek 忽略此参数恒并行，解析端按 id 分槽本来
            // 就扛得住（ChatStreamParser + AgentLoop 多槽），不依赖这个开关
            "parallel_tool_calls": true,
        });
        // 思考开关（deepseek/glm 格式 {"type":"enabled"/"disabled"}）。每一轮都明说开还是关：
        // 不发就是服务端默认，各家不一样
        let thinking_type = match self.config.thinking {
            ThinkingLevel::Off => "disabled",
            ThinkingLevel::Low | ThinkingLevel::Medium | ThinkingLevel::High => "enabled",
        };
        body["thinking"] = json!({ "type": thinking_type });
        // tools 仅在非空时插入字段（空时发 "tools": null 会被严格的服务商拒绝）
        if !tools.is_empty() {
            body["tools"] = Value::Array(Self::convert_tools(tools));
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

        // 解析器跨 chunk 有状态（tool_calls 的 index→id 映射），用 Mutex 持有
        let parser =
            std::sync::Mutex::new(ChatStreamParser::with_field(self.thinking_field.clone()));
        Ok(crate::http::sse_stream(resp, move |data| {
            match parser.lock() {
                Ok(mut parser) => parser.parse_event(data),
                Err(_) => vec![Err(ModelApiError::StreamParse("parser poisoned".into()))],
            }
        }))
    }
}

#[async_trait]
impl ModelApi for OpenaiCompletions {
    async fn stream_generation(
        &self,
        system: &str,
        messages: &[ModelMessage],
        tools: &[ToolDef],
    ) -> Result<GenerationStream, ModelApiError> {
        Ok(GenerationStream::new(
            self.stream_chat(system, messages, tools).await?,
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
        let thinking_field = *self.thinking_field.lock().expect("thinking_field 未被毒化");
        let mut body = json!({
            "model": selected_model,
            "messages": Self::convert_messages(
                system,
                messages,
                vision,
                self.config.no_vision(),
                thinking_field,
            ),
            "temperature": self.config.temperature.filter(|temperature| *temperature > 0.0),
            "max_tokens": self.config.max_tokens,
            "max_completion_tokens": self.config.max_tokens,
            "stream": false,
        });
        // 工具定义是缓存前缀的第一段：少带一个，后面整段历史都不命中
        if !tools.is_empty() {
            body["tools"] = Value::Array(Self::convert_tools(tools));
        }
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
        let json: Value = resp
            .json()
            .await
            .map_err(|e| ModelApiError::Serialization(e.to_string()))?;
        Ok(json["choices"]
            .get(0)
            .and_then(|c| c["message"]["content"].as_str())
            .unwrap_or("")
            .to_string())
    }
}

/// 用户贴图与工具结果图片共用；物化失败降级为纯文字提示。
fn chat_image_message(path: &str, vision: bool, no_vision: &str) -> Value {
    // 非 vision 模型发图会被 400，降级为文字占位（模型仍能从文件读取结果文字部分了解情况）
    if !vision {
        return json!({ "role": "user", "content": no_vision });
    }
    match super::image::read_image_data(path, super::image::OPENAI_IMAGE_BASE64_LIMIT) {
        Ok(img) => json!({
            "role": "user",
            "content": [{
                "type": "image_url",
                "image_url": { "url": img.data_url() },
            }],
        }),
        Err(e) => json!({
            "role": "user",
            "content": super::image::image_unavailable_text(path, &e),
        }),
    }
}

/// Chat 流式解析器（跨 chunk 有状态）
///
/// 状态的由来：OpenAI 流式格式中 tool_calls[i] 的 id + function.name 只在
/// 该调用的首个 chunk 出现，后续 chunk 只带 index + arguments 片段——
/// 并行多调用时必须记住 index→id 映射，Delta 事件才能带上正确 id，
/// AgentLoop 才能按 id 分槽拼参数（否则参数会串到别的调用上）。

struct ChatStreamParser {
    /// 与 OpenaiCompletions 共享：探测到的字段名回传也用它
    thinking_field: std::sync::Arc<std::sync::Mutex<&'static str>>,
    /// tool_calls[index] → call id（各调用的首个 chunk 学到）
    tool_ids: std::collections::HashMap<u32, String>,
}

impl ChatStreamParser {
    /// 测试用：不共享字段名，从默认值起探测
    #[cfg(test)]
    fn new() -> Self {
        Self::with_field(std::sync::Arc::new(std::sync::Mutex::new(
            DEFAULT_CHAT_THINKING_FIELD,
        )))
    }

    fn with_field(thinking_field: std::sync::Arc<std::sync::Mutex<&'static str>>) -> Self {
        Self {
            thinking_field,
            tool_ids: std::collections::HashMap::new(),
        }
    }

    fn parse_event(&mut self, data: &str) -> Vec<Result<GenerationEvent, ModelApiError>> {
        let mut events: Vec<Result<GenerationEvent, ModelApiError>> = Vec::new();

        // [DONE] 标记：usage 应已在前一个 chunk 发出；若无则补空 Done
        if data.trim() == "[DONE]" {
            events.push(Ok(GenerationEvent::Done {
                usage: Usage {
                    input_tokens: 0,
                    output_tokens: 0,
                    ..Default::default()
                },
            }));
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

        if let Some(choices) = json["choices"].as_array() {
            for choice in choices {
                let delta = &choice["delta"];

                // 候选字段按序探测：首个带非空思考的字段定下这一端点的字段名，
                // 后续 delta 直接命中（多数端点恒定用 reasoning_content）
                for candidate in CHAT_THINKING_FIELDS {
                    let Some(text) = delta[candidate].as_str() else {
                        continue;
                    };
                    if text.is_empty() {
                        continue;
                    }
                    let mut field = self.thinking_field.lock().expect("thinking_field 未被毒化");
                    *field = candidate;
                    events.push(Ok(GenerationEvent::ThinkingDelta {
                        text: text.to_string(),
                    }));
                    break;
                }

                if let Some(c) = delta["content"].as_str()
                    && !c.is_empty()
                {
                    events.push(Ok(GenerationEvent::TextDelta {
                        text: c.to_string(),
                    }));
                }

                if let Some(tcs) = delta["tool_calls"].as_array() {
                    for tc in tcs {
                        let index = tc["index"].as_u64().unwrap_or(0) as u32;
                        // id + function.name 同时出现 → 新调用开始（学习 index→id）
                        if let Some(id) = tc["id"].as_str()
                            && let Some(name) = tc["function"]["name"].as_str()
                        {
                            self.tool_ids.insert(index, id.to_string());
                            events.push(Ok(GenerationEvent::ToolCallBegin {
                                id: id.to_string(),
                                name: name.to_string(),
                            }));
                        }
                        // function.arguments 片段 → ToolCallDelta（id 查映射，并行调用不串槽）
                        if let Some(args) = tc["function"]["arguments"].as_str()
                            && !args.is_empty()
                        {
                            events.push(Ok(GenerationEvent::ToolCallDelta {
                                // 首个 chunk 还没到时 id 未知：空 id 交给拼装端兜底（见 ReplyAccumulator）
                                id: self.tool_ids.get(&index).cloned().unwrap_or_default(),
                                args_json: args.to_string(),
                            }));
                        }
                    }
                }

                if let Some(fr) = choice["finish_reason"].as_str()
                    && fr == "tool_calls"
                {
                    events.push(Ok(GenerationEvent::ToolCallEnd { id: String::new() }));
                }
            }
        }

        // usage（include_usage 的末尾 chunk，choices 可能为空）
        //
        // 口径假设：本走线的 prompt_tokens 是总数（OpenAI / deepseek 口径，
        // 命中部分已在里面），cached 只取「其中命中」的子集。若某个网关按
        // Anthropic 口径给数（prompt_tokens 不含命中），这里会少算 input——
        // 那种端点属于 anthropic 走线，不该配成 chat
        if let Some(u) = json.get("usage")
            && !u.is_null()
        {
            events.push(Ok(GenerationEvent::Done {
                usage: Usage {
                    input_tokens: u["prompt_tokens"].as_u64().unwrap_or(0) as u32,
                    output_tokens: u["completion_tokens"].as_u64().unwrap_or(0) as u32,
                    cached_input_tokens: u["prompt_tokens_details"]["cached_tokens"]
                        .as_u64()
                        .or_else(|| u["cache_read_input_tokens"].as_u64())
                        .or_else(|| u["prompt_cache_hit_tokens"].as_u64())
                        .unwrap_or(0) as u32,
                    ..Default::default()
                },
            }));
        }

        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{capture_request, request_body};

    #[test]
    fn parse_text_delta() {
        let data = r#"{"choices":[{"delta":{"content":"hello"}}]}"#;
        let events = ChatStreamParser::new().parse_event(data);
        assert!(matches!(events[0], Ok(GenerationEvent::TextDelta { .. })));
    }

    #[test]
    fn parse_reasoning_content() {
        // GLM/DeepSeek 思考链：reasoning_content（事实标准字段名）
        let data = r#"{"choices":[{"delta":{"reasoning_content":"思考中..."}}]}"#;
        let events = ChatStreamParser::new().parse_event(data);
        assert!(matches!(
            events[0],
            Ok(GenerationEvent::ThinkingDelta { .. })
        ));
    }

    /// 少数兼容端点用 reasoning 而不是 reasoning_content：首个非空 delta 定下字段名
    #[test]
    fn probes_the_thinking_field_and_remembers_it() {
        let mut parser = ChatStreamParser::new();
        let data = r#"{"choices":[{"delta":{"reasoning":"换个字段名"}}]}"#;
        let events = parser.parse_event(data);
        assert!(
            events.iter().any(|e| matches!(
                e,
                Ok(GenerationEvent::ThinkingDelta { text }) if text == "换个字段名"
            )),
            "别名端点的思考要能解析出来：{events:?}"
        );
        assert_eq!(
            *parser
                .thinking_field
                .lock()
                .expect("thinking_field 未被毒化"),
            "reasoning"
        );
    }

    #[test]
    fn parse_tool_call_begin() {
        let data = r#"{"choices":[{"delta":{"tool_calls":[{"id":"call_1","function":{"name":"read_file"}}]}}]}"#;
        let events = ChatStreamParser::new().parse_event(data);
        assert!(matches!(
            events[0],
            Ok(GenerationEvent::ToolCallBegin { .. })
        ));
    }

    #[test]
    fn parse_usage_done() {
        let data = r#"{"choices":[],"usage":{"prompt_tokens":100,"completion_tokens":50,"prompt_tokens_details":{"cached_tokens":70}}}"#;
        let events = ChatStreamParser::new().parse_event(data);
        assert!(matches!(&events[0], Ok(GenerationEvent::Done { usage })
            if usage.input_tokens == 100
                && usage.output_tokens == 50
                && usage.cached_input_tokens == 70));
    }

    #[test]
    fn parse_done_marker() {
        let events = ChatStreamParser::new().parse_event("[DONE]");
        assert!(matches!(events[0], Ok(GenerationEvent::Done { .. })));
    }

    /// deepseek 形态：命中数在 prompt_cache_hit_tokens，prompt_tokens 是总数
    #[test]
    fn parse_usage_done_reads_deepseek_cache_fields() {
        let data = r#"{"choices":[],"usage":{"prompt_tokens":569,"completion_tokens":8,"prompt_cache_hit_tokens":384}}"#;
        let events = ChatStreamParser::new().parse_event(data);
        assert!(matches!(&events[0], Ok(GenerationEvent::Done { usage })
            if usage.input_tokens == 569
                && usage.cached_input_tokens == 384));
    }

    #[test]
    fn parallel_tool_calls_routed_by_index() {
        // 并行两调用（deepseek 恒并行场景）：id 只在首 chunk 出现，
        // 后续 arguments 片段按 index 路由到正确 id，不串槽
        let mut p = ChatStreamParser::new();
        let begin = p.parse_event(
            r#"{"choices":[{"delta":{"tool_calls":[
                {"index":0,"id":"call_a","function":{"name":"read_file","arguments":""}},
                {"index":1,"id":"call_b","function":{"name":"grep","arguments":""}}
            ]}}]}"#,
        );
        assert_eq!(begin.len(), 2);
        let d1 = p.parse_event(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"pa"}}]}}]}"#,
        );
        let d2 = p.parse_event(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":1,"function":{"arguments":"{\"q\""}}]}}]}"#,
        );
        let d3 = p.parse_event(
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"th\":\"a.rs\"}"}}]}}]}"#,
        );
        let delta_id = |e: &Result<GenerationEvent, ModelApiError>| match e {
            Ok(GenerationEvent::ToolCallDelta { id, .. }) => id.clone(),
            _ => String::new(),
        };
        assert_eq!(delta_id(&d1[0]), "call_a");
        assert_eq!(delta_id(&d2[0]), "call_b");
        assert_eq!(delta_id(&d3[0]), "call_a");
    }

    #[test]
    fn convert_thinking_roundtrip() {
        // 工具轮 assistant（含思考）→ 回传 reasoning_content 顶层字段（deepseek 官方规矩）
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
        let out = OpenaiCompletions::convert_messages(
            "sys",
            &msgs,
            false,
            "<no-vision>",
            DEFAULT_CHAT_THINKING_FIELD,
        );
        assert_eq!(out[1]["reasoning_content"], "需要先读文件");
        assert_eq!(out[1]["tool_calls"][0]["id"], "call_1");
    }

    #[test]
    fn image_projection_vision_on_off() {
        let (_dir, path) = crate::tests::write_test_png("wem_test_chat.png");
        let msgs = vec![ModelMessage {
            role: Role::User,
            content: vec![ContentBlock::Image {
                path: path.clone(),
                width: None,
                height: None,
            }],
        }];
        let on = OpenaiCompletions::convert_messages(
            "sys",
            &msgs,
            true,
            "<no-vision>",
            DEFAULT_CHAT_THINKING_FIELD,
        );
        assert_eq!(on[1]["content"][0]["type"], "image_url");
        assert!(
            on[1]["content"][0]["image_url"]["url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        // vision=false：降级文字占位（纯文本模型收图会 400）
        let off = OpenaiCompletions::convert_messages(
            "sys",
            &msgs,
            false,
            "<no-vision>",
            DEFAULT_CHAT_THINKING_FIELD,
        );
        assert_eq!(off[1]["content"].as_str().unwrap(), "<no-vision>");
    }

    #[test]
    fn tool_result_image_split_to_user_message() {
        // 工具结果里的图片：文字进 role:tool（字符串），图拆相邻 user 消息发
        let (_dir, path) = crate::tests::write_test_png("wem_test_chat_tool.png");
        let msgs = vec![ModelMessage {
            role: Role::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "call_1".into(),
                content: vec![
                    ContentBlock::Text {
                        text: "(image: a.png, 0.1 KB)".into(),
                    },
                    ContentBlock::Image {
                        path: path.clone(),
                        width: None,
                        height: None,
                    },
                ],
                is_error: false,
                artifact: None,
                task_id: None,
                tags: Vec::new(),
            }],
        }];
        let out = OpenaiCompletions::convert_messages(
            "sys",
            &msgs,
            true,
            "<no-vision>",
            DEFAULT_CHAT_THINKING_FIELD,
        );
        assert_eq!(out[1]["role"], "tool");
        assert_eq!(out[1]["tool_call_id"], "call_1");
        assert_eq!(
            out[1]["content"].as_str().unwrap(),
            "(image: a.png, 0.1 KB)"
        );
        assert_eq!(out[2]["content"][0]["type"], "image_url");
    }

    #[test]
    fn multi_tool_round_images_flush_after_all_tools() {
        // 同一轮双工具结果（配对铁律：合并在一条 user 消息），第一个带图：
        // 图片消息必须排在全部 tool 消息之后——OpenAI 严格校验 assistant(tool_calls)
        // 后紧跟 tool 消息，中间插 user 会 400
        let (_dir, path) = crate::tests::write_test_png("wem_test_chat_multi.png");
        let msgs = vec![ModelMessage {
            role: Role::User,
            content: vec![
                ContentBlock::ToolResult {
                    tool_use_id: "call_a".into(),
                    content: vec![
                        ContentBlock::Text {
                            text: "read image".into(),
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
        let out = OpenaiCompletions::convert_messages(
            "sys",
            &msgs,
            true,
            "<no-vision>",
            DEFAULT_CHAT_THINKING_FIELD,
        );
        assert_eq!(out[1]["role"], "tool");
        assert_eq!(out[1]["tool_call_id"], "call_a");
        assert_eq!(out[2]["role"], "tool");
        assert_eq!(out[2]["tool_call_id"], "call_b");
        assert_eq!(out[3]["role"], "user");
        assert_eq!(out[3]["content"][0]["type"], "image_url");
    }

    /// 会话头占位在协议层真被换掉：假服务端接住请求，头里带的是 prompt_cache_key 的值
    #[tokio::test]
    async fn session_placeholder_header_carries_the_prompt_cache_key() {
        let (base_url, server) =
            capture_request(r#"{"choices":[{"message":{"content":"ok"}}]}"#).await;

        let config = EndpointConfig {
            base_url: format!("{base_url}/v1"),
            model: "test-model".into(),
            api_key: "test-key".into(),
            http_headers: std::collections::HashMap::from([(
                "x-opencode-session".to_string(),
                "${session_id}".to_string(),
            )]),
            no_vision_text: Some("<no-vision>".into()),
            prompt_cache_key: Some("main-session-1".into()),
            ..EndpointConfig::default()
        };
        let api = OpenaiCompletions::new(config);
        let text = api
            .complete_generation("sys", &[], &[])
            .await
            .expect("假服务端回了 200 与一句话");
        assert_eq!(text, "ok");

        let received = server.await.expect("假服务端任务正常收尾");
        assert!(
            received
                .to_ascii_lowercase()
                .contains("x-opencode-session: main-session-1"),
            "{received}"
        );
    }

    /// 四档在请求体里都明说开关：off 发 disabled，其余发 enabled。不发就是服务端默认，
    /// 各家不一样，所以没有「不带这个字段」的档
    #[tokio::test]
    async fn every_thinking_level_states_the_chat_switch_in_the_request() {
        const REPLY: &str =
            "data: {\"choices\":[{\"delta\":{\"content\":\"ok\"}}]}\n\ndata: [DONE]\n\n";
        for (level, expected) in [
            (ThinkingLevel::Off, "disabled"),
            (ThinkingLevel::Low, "enabled"),
            (ThinkingLevel::Medium, "enabled"),
            (ThinkingLevel::High, "enabled"),
        ] {
            let (base_url, server) = capture_request(REPLY).await;
            let config = EndpointConfig {
                base_url,
                no_vision_text: Some("<no-vision>".into()),
                ..EndpointConfig::default()
            }
            .for_turn("test-model".into(), None, level);
            let stream = OpenaiCompletions::new(config)
                .stream_generation("sys", &[], &[])
                .await
                .expect("建流");
            stream.finish().await.expect("流读到尾");

            let body = request_body(&server.await.expect("假服务端收到请求"));
            assert_eq!(body["thinking"], json!({ "type": expected }), "{level:?}");
            assert!(
                body.get("reasoning_effort").is_none(),
                "Chat 协议只发开关：{body}"
            );
        }
    }

    /// Chat 这一版是 None 档：ToolChange 块被忽略，同消息的 Text 照常发 user 文本，
    /// 不会把未知块塞进请求
    #[test]
    fn tool_change_blocks_are_ignored_and_text_remains() {
        let msgs = vec![ModelMessage {
            role: Role::User,
            content: vec![
                ContentBlock::Text {
                    text: "工具变化".into(),
                },
                ContentBlock::ToolChange {
                    added: vec![ToolDef {
                        name: "grep".into(),
                        description: "搜索".into(),
                        input_schema: json!({ "type": "object" }),
                    }],
                    removed: Vec::new(),
                },
            ],
        }];
        let out = OpenaiCompletions::convert_messages(
            "sys",
            &msgs,
            false,
            "<no-vision>",
            DEFAULT_CHAT_THINKING_FIELD,
        );
        assert_eq!(out.len(), 2);
        assert_eq!(out[1], json!({ "role": "user", "content": "工具变化" }));
    }
}
