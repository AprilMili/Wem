//! 集成测试共用的设施：数据根隔离与按脚本吐事件的 mock 模型。
//!
//! 集成测试拿不到 lib 的 #[cfg(test)] 模块，所以各测试文件共用这一份。
//! 目录形式（support/mod.rs）而不是 support.rs：顶层的 tests/*.rs 每个都会
//! 被当成一个独立测试 crate 编译，这个文件没有用例，不该单独成 crate
//!
//! 各测试 crate 只用到这里的一部分（assembly 不需要工具调用与闸门），
//! 未用到的变体在每个 crate 里都会报 dead_code：共用模块按 crate 各取所需，
//! 不是死代码，整个模块放行
#![allow(dead_code)]

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use futures::{StreamExt, stream};

use wem_agent::agent::endpoints::Catalog;
use wem_agent_core::model::vocabulary::Usage;
use wem_agent_core::model::{
    EndpointConfig, GenerationEvent, GenerationEventStream, GenerationStream, ModelApi,
    ModelApiError,
};

// ─── 数据根隔离 ─────────────────────────────────────────────────

/// 本进程的 WEM_DATA_ROOT 与家目录（USERPROFILE / HOME）指到同一个独占临时目录：
/// 这些用例真的会跑工具、存快照，产物不该落进开发者那份真实数据根（仓库旁的
/// .wem_develop）。家目录必须一起搬：WEM_DATA_ROOT 管不到它，全局助手的工作区
/// （~/.wem/workspace）直接读家目录。
///
/// 环境变量是进程级的，必须在建第一个会话之前设置。目录不删：静态量在进程
/// 退出时不跑析构，能覆盖整个测试进程生命周期的只有不删——名字带前缀，垃圾
/// 一眼认得出。
pub fn isolate_data_root() {
    static DATA_ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DATA_ROOT.get_or_init(|| {
        let dir = tempfile::Builder::new()
            .prefix("wem-test-")
            .tempdir()
            .expect("系统临时目录不可用，测试无法隔离数据根");
        // SAFETY: 只在第一次进入时写一次，此后不再修改；进程内并发读安全
        unsafe {
            std::env::set_var("WEM_DATA_ROOT", dir.path());
            // ~ 只认这两个变量（Windows 优先 USERPROFILE），家目录跟着搬
            std::env::set_var("USERPROFILE", dir.path());
            std::env::set_var("HOME", dir.path());
        }
        dir
    });
}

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
}

impl MockProtocol {
    pub fn new(steps: Vec<Step>) -> Self {
        Self {
            steps: Mutex::new(steps.into()),
            call_log: Mutex::new(Vec::new()),
            compact_gate: None,
            compact_error: None,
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

    pub fn call_count(&self) -> usize {
        self.call_log.lock().unwrap().len()
    }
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
        let done = || {
            Ok(GenerationEvent::Done {
                usage: Usage {
                    input_tokens: 10,
                    output_tokens: 5,
                    ..Default::default()
                },
            })
        };
        let stream: GenerationEventStream = match step {
            Some(Step::Fail(e)) => return Err(e),
            Some(Step::Text(t)) => Box::pin(stream::iter(vec![
                Ok(GenerationEvent::TextDelta { text: t }),
                done(),
            ])),
            Some(Step::ToolCall { name, args }) => Box::pin(stream::iter(vec![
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
            ])),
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
    let mut info = wem_agent::agent::endpoints::EndpointInfo::blank("mock");
    info.models = models
        .iter()
        .map(|id| wem_agent::agent::endpoints::ModelInfo {
            id: (*id).to_string(),
            capabilities: Some(wem_agent_core::model::ModelCapabilities {
                context_window: ctx.unwrap_or(200_000),
                max_output: 8_192,
                input: wem_agent_core::model::ModelInput {
                    text: true,
                    image: false,
                },
                reasoning: false,
                thinking_levels: Vec::new(),
                cost: wem_agent_core::model::ModelCost::default(),
            }),
        })
        .collect();
    Catalog::from_endpoints_with(
        vec![(EndpointConfig::default(), info)],
        Arc::new(move |_, _: &EndpointConfig| provider.clone() as Arc<dyn ModelApi>),
    )
    .expect("装配测试用的模型登记表")
}
