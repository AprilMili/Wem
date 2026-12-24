//! sessions 场景测试的设施：按脚本吐事件的 mock 模型与测试用模型目录。
//!
//! 集成测试拿不到 lib 的 #[cfg(test)] 模块，所以单独放一份。
//! 目录形式（support/mod.rs）而不是 support.rs：顶层的 tests/*.rs 每个都会
//! 被当成一个独立测试 crate 编译，这个文件没有用例，不该单独成 crate
//!
//! 要落盘的用例各自建 TempDir 当数据根传给被测入口：没有进程级的数据根，
//! 也不改环境变量

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream};

use wem_agent::agent::catalog::Catalog;
use wem_agent_core::model::vocabulary::Usage;
use wem_agent_core::model::{
    GenerationEvent, GenerationEventStream, GenerationStream, ModelApi, ModelApiError,
};
use wem_provider::EndpointConfig;

// ─── Mock provider（按脚本吐事件）─────────────────────────────

pub enum Step {
    /// 一整段文本 + Done
    Text(String),
    /// 一次工具调用（Begin/Delta/End）+ Done
    ToolCall {
        name: String,
        args: serde_json::Value,
    },
    /// 一次工具调用，参数给原始串（模拟模型吐出的非法 JSON：尾巴脏 / 双编码）
    ToolCallRaw { name: String, args_json: String },
    /// 卡在闸门上的一次工具调用：测试放行（release_held_step）之后才吐。把「这一步
    /// 还在跑」的窗口交到测试手里——窗口里改的东西，要到下一步才生效
    HeldToolCall {
        name: String,
        args: serde_json::Value,
    },
    /// 建立阶段失败
    Fail(ModelApiError),
    /// 流中途断（吐了一段文本后 Err）
    BrokenStream(String),
    /// 先等待再吐文本：给测试留出「轮次仍在跑」的窗口（排队 / 中断场景）
    Sleep(Duration, String),
}

pub struct MockProtocol {
    steps: Mutex<VecDeque<Step>>,
    /// 每次 stream 调用收到的消息数（断言重发次数与重发时的上下文变化）
    call_log: Mutex<Vec<usize>>,
    /// 压缩摘要的闸门：设了就把 complete_generation 卡到测试放行
    compact_gate: Option<Arc<tokio::sync::Semaphore>>,
    /// 设了就让 complete_generation 直接失败，带这个原因
    compact_error: Option<String>,
    /// HeldToolCall 的闸门：测试放行才吐那一步
    step_gate: Arc<tokio::sync::Semaphore>,
}

impl MockProtocol {
    pub fn new(steps: Vec<Step>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            call_log: Mutex::new(Vec::new()),
            compact_gate: None,
            compact_error: None,
            step_gate: Arc::new(tokio::sync::Semaphore::new(0)),
        }
    }

    /// 摘要卡到放行：用来证明调用方没在等摘要
    pub fn holding_compact(mut self) -> Self {
        self.compact_gate = Some(Arc::new(tokio::sync::Semaphore::new(0)));
        self
    }

    pub fn release_compact(&self) {
        self.compact_gate
            .as_ref()
            .expect("没设闸门的 mock 调了 release_compact")
            .add_permits(1);
    }

    pub fn failing_compact(mut self, reason: &str) -> Self {
        self.compact_error = Some(reason.to_string());
        self
    }

    /// 放行卡在闸门上的那一步
    pub fn release_held_step(&self) {
        self.step_gate.add_permits(1);
    }

    pub fn call_count(&self) -> usize {
        self.call_log.lock().unwrap().len()
    }
}

/// 一次模型调用的收尾：回报一份用量（UsageReported 事件、统计与校准都从它取）
fn done() -> Result<GenerationEvent, ModelApiError> {
    Ok(GenerationEvent::Done {
        usage: Usage {
            input_tokens: 10,
            output_tokens: 5,
            ..Default::default()
        },
    })
}

/// 一次工具调用的完整事件：Begin / Delta / End，加收尾
fn tool_call(name: String, args: serde_json::Value) -> Vec<Result<GenerationEvent, ModelApiError>> {
    vec![
        Ok(GenerationEvent::ToolCallBegin {
            id: "call-1".into(),
            name,
        }),
        Ok(GenerationEvent::ToolCallDelta {
            id: "call-1".into(),
            args_json: args.to_string(),
        }),
        Ok(GenerationEvent::ToolCallEnd { id: String::new() }),
        done(),
    ]
}

#[async_trait]
impl ModelApi for MockProtocol {
    async fn stream_generation(
        &self,
        _system: &str,
        messages: &[wem_agent_core::model::vocabulary::ModelMessage],
        _tools: &[wem_agent_core::model::ToolDef],
    ) -> Result<GenerationStream, ModelApiError> {
        self.call_log.lock().unwrap().push(messages.len());
        let step = self.steps.lock().unwrap().pop_front();
        let stream: GenerationEventStream = match step {
            Some(Step::Fail(e)) => return Err(e),
            Some(Step::Text(t)) => Box::pin(stream::iter(vec![
                Ok(GenerationEvent::TextDelta { text: t }),
                done(),
            ])),
            Some(Step::ToolCall { name, args }) => Box::pin(stream::iter(tool_call(name, args))),
            Some(Step::HeldToolCall { name, args }) => {
                let gate = self.step_gate.clone();
                Box::pin(
                    stream::once(async move {
                        gate.acquire().await.expect("测试闸门不会被关闭").forget();
                        tool_call(name, args)
                    })
                    .flat_map(stream::iter),
                )
            }
            Some(Step::ToolCallRaw { name, args_json }) => Box::pin(stream::iter(vec![
                Ok(GenerationEvent::ToolCallBegin {
                    id: "call-1".into(),
                    name,
                }),
                Ok(GenerationEvent::ToolCallDelta {
                    id: "call-1".into(),
                    args_json,
                }),
                Ok(GenerationEvent::ToolCallEnd { id: String::new() }),
                done(),
            ])),
            Some(Step::BrokenStream(t)) => Box::pin(stream::iter(vec![
                Ok(GenerationEvent::TextDelta { text: t }),
                Err(ModelApiError::StreamParse("connection reset".into())),
            ])),
            Some(Step::Sleep(delay, t)) => Box::pin(
                stream::once(async move {
                    tokio::time::sleep(delay).await;
                    t
                })
                .flat_map(move |text| {
                    stream::iter(vec![Ok(GenerationEvent::TextDelta { text }), done()])
                }),
            ),
            // 脚本耗尽：安静收尾（模型不再调用工具）
            None => Box::pin(stream::iter(vec![done()])),
        };
        Ok(GenerationStream::new(stream))
    }

    async fn complete_generation(
        &self,
        _system: &str,
        _messages: &[wem_agent_core::model::vocabulary::ModelMessage],
        _tools: &[wem_agent_core::model::ToolDef],
    ) -> Result<String, ModelApiError> {
        if let Some(reason) = &self.compact_error {
            return Err(ModelApiError::Network(reason.clone()));
        }
        if let Some(gate) = &self.compact_gate {
            // 闸门没有人会关：拿到许可才往下走
            gate.acquire().await.expect("测试闸门不会被关闭").forget();
        }
        // 压缩摘要的 mock 产出
        Ok("(mock compact summary)".to_string())
    }
}

// ─── 模型目录 ───────────────────────────────────────────────────

/// 测试用的模型登记表：models[0] 是默认模型（ctx = 每个模型声明的窗口），
/// 所有模型都由同一个 mock 提供服务
pub fn mock_catalog(provider: Arc<MockProtocol>, models: &[&str], ctx: Option<u32>) -> Catalog {
    let windows = models
        .iter()
        .map(|id| (*id, ctx.unwrap_or(200_000)))
        .collect::<Vec<_>>();
    mock_catalog_with_windows(provider, &windows)
}

/// 各模型自带窗口的登记表：窗口影响预算的用例（切到小窗口模型）用它
pub fn mock_catalog_with_windows(provider: Arc<MockProtocol>, models: &[(&str, u32)]) -> Catalog {
    let mut info = wem_agent::agent::catalog::EndpointInfo::blank("mock");
    info.models = models
        .iter()
        .map(
            |(id, context_window)| wem_agent::agent::catalog::ModelInfo {
                id: (*id).to_string(),
                capabilities: Some(wem_agent_core::model::ModelCapabilities {
                    context_window: *context_window,
                    max_output: 8_192,
                    input: wem_agent_core::model::ModelInput {
                        text: true,
                        image: false,
                    },
                    thinking_levels: Vec::new(),
                    cost: wem_agent_core::model::ModelCost::default(),
                    tool_updates: wem_agent_core::model::ToolUpdateSupport::None,
                }),
                thinking: None,
            },
        )
        .collect();
    Catalog::from_endpoints_with(
        vec![(EndpointConfig::default(), info)],
        Arc::new(move |_, _: &EndpointConfig| provider.clone() as Arc<dyn ModelApi>),
    )
    .expect("装配测试用的模型登记表")
}
