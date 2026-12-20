# 业务层怎么用 agent core

你在业务层（`wem-agent`）写代码。用户在界面敲了一句「修好失败的测试」，daemon 把这句话交给你（`Session::start_chat`）。你得让一个 agent 把它处理掉，处理的过程中把每一步报回界面，把对话写进数据库。

agent 本身在 `wem-agent-core` 里。它不认识会话、数据库和配置文件，只认识业务交给它的东西。所以业务用 core 就三件事：起 agent 的时候把它要的东西交齐；来一句话的时候交给它；它跑起来以后读它的事件流、替它落库。下面沿着这句话的路径走一遍，每一步都给出仓库里的代码。

先把三步的骨架放在这里，示意用，字段省略了：

```rust
// 1. 起 agent：交齐东西，拿到一个 runtime
let runtime = Arc::new(Mutex::new(AgentRuntime::new(AgentRuntimeInit { deps, /* … */ })));
// 2. 来了一句话：交给它
AgentRuntime::deliver(&runtime, &session_id, Delivery { input, /* … */ }).await?;
// 3. 它跑起来后：读事件流
let mut events = stream.subscribe();
while let Ok(update) = events.recv().await { /* 把 update 翻译给界面 */ }
```

代码都从仓库原样摘，省略的地方用 `// …` 标出。Run 指一次完整的干活：从一句话进来，到 agent 停手。

## 起 agent：三样必给，其余默认

core 跑一轮要做的事不少：调模型、执行工具、拼上下文、报事件。每一样它都只会调接口，接口背后是谁它不知道。所以起 agent 之前，业务要先定下这些接口是谁。这些依赖装在 `RuntimeDeps` 里（`wem-agent-core/src/agent/runtime/agent.rs`），构造只收三样：

```rust
pub fn new(
    selector: Arc<dyn ModelSelector>,                 // 这一轮用哪个模型
    context_factory: Arc<dyn ContextManagerFactory>,  // 上下文管理器怎么造
    prompt: Arc<dyn PromptText>,                      // 循环自己说的话
) -> Self
```

只收这三样，是因为内核按自己的边界给不了它们的默认值。用哪个模型是产品的配置，内核不读配置文件。上下文怎么拼装、怎么压缩、怎么计量是产品的实现：环境块写什么、说明书从哪来、压缩策略选哪种，内核只知道在固定的点要问哪几类问题。循环自己说的那 8 句话（催报告、坏调用说明、取消占位这些）是产品文案，内核不带字符串。

其余字段全由内核自己的默认实现填。下面是 `new` 的函数体，每一行就是一个默认值（`wem-agent-core/src/agent/runtime/agent.rs`）：

```rust
Self {
    agent_id: None,
    selector,
    working_dir: std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from(".")),
    budget_tokens: None,
    context_max_tokens: None,
    allowed_tools: Vec::new(),
    system_prompt_override: None,
    // 空规则集：没有 deny / ask，一切按默认放行
    permission: Arc::new(Mutex::new(PermissionEngine::from_parts(
        RuleSet::default(),
        std::path::Path::new("."),
        Vec::new(),
        false,
    ))),
    tools: Arc::new(ToolRegistry::new()),
    execution: Arc::new(ExecutionResources::without_capabilities()),
    hooks: SharedHooks::new(Arc::new(HookEngine::new(Vec::new()))),
    artifact_store: Arc::new(MemoryArtifactStore::default()),
    stats: Arc::new(MemoryStats::default()),
    // 身份占位：产品按 scope / agent 换成会话的事件流
    sink: Arc::new(AgentEventStream::new("standalone", "main")),
    projector: ContextProjector,
    context_factory,
    surface: Arc::new(AllTools),
    prompt,
    recorder: Arc::new(InMemoryRecorder::default()),
}
```

字段本身长这样（注释略，类型就是业务要交的东西）：

```rust
pub struct RuntimeDeps {
    pub agent_id: Option<String>,
    pub selector: Arc<dyn ModelSelector>,
    pub working_dir: std::path::PathBuf,
    pub budget_tokens: Option<u64>,
    pub context_max_tokens: Option<u32>,
    pub allowed_tools: Vec<String>,
    pub system_prompt_override: Option<String>,
    pub permission: Arc<Mutex<PermissionEngine>>,
    pub tools: Arc<ToolRegistry>,
    pub execution: Arc<ExecutionResources>,
    pub hooks: SharedHooks,
    pub artifact_store: Arc<dyn crate::agent::tools::ArtifactStore>,
    pub stats: Arc<dyn StatsSink>,
    pub sink: Arc<AgentEventStream>,
    pub projector: ContextProjector,
    pub context_factory: Arc<dyn ContextManagerFactory>,
    pub surface: Arc<dyn crate::agent::tools::ToolSurface>,
    pub prompt: Arc<dyn crate::agent::prompt_text::PromptText>,
    pub recorder: Arc<dyn RunRecorder>,
}
```

业务的 `create_agent`（`wem-agent/src/agent/assembly/create_agent.rs`）先解析三样必给的，再用 `new` 打底，把产品交齐的字段盖上去。三样里，模型路由优先用产品给的 `ConfigSelector`（它读会话配置表）；没给就按配置里的模型名在目录里解析。上下文管理器工厂是产品的 `ContextManagerDeps`：文案、环境探针、记录出口、配置快照、压缩策略都在它手里。文案就是装配环境里的那一份：

```rust
let settings = runtime_config::load(&env.settings);
// 两档额度在这里定档：内核只收算好的一个数
let context_max_tokens = settings.context_limits.max_tokens_for(identity.kind);
let window = settings.catalog.resolve_window(&config.model).1;
let selector = env
    .selector
    .clone()
    .unwrap_or_else(|| Arc::new(ByNameSelector::new(config.clone(), settings.clone())));
let context_factory = Arc::new(ContextManagerDeps {
    prompt: env.prompt.clone(),
    probe: env.probe.clone(),
    // 与 RuntimeDeps.recorder 是同一个实例：消息记录只有这一条写路径
    recorder: env.recorder.clone(),
    snapshot: env.settings.clone(),
    compaction: compaction_strategy_of(config),
});
let mut deps = RuntimeDeps::new(selector, context_factory, env.prompt.clone());
deps.agent_id = identity.agent_key.clone();
deps.working_dir = config.working_dir.clone();
// …budget_tokens、context_max_tokens、allowed_tools、system_prompt_override
deps.permission = env.permission.clone();
deps.tools = env.tools.clone();
deps.execution = env.execution.clone();
deps.artifact_store = env.artifacts.clone();
deps.hooks = env.hooks.clone();
deps.stats = env.stats.clone();
deps.sink = env.sink.clone();
deps.surface = Arc::new(SessionToolSurface::new(
    env.enabled_sources.clone(),
    identity.kind,
));
deps.recorder = env.recorder.clone();
```

盖上去的值来自 `AssemblyEnv`（`wem-agent/src/agent/assembly/env.rs`）。产品在 `SessionRegistry` 里按会话填它（`agent/sessions/registry.rs`）：数据库记录器、会话的事件流、读盘装好的权限引擎、`ConfigSelector`、钩子的共享句柄。没有产品的调用方用 `AssemblyEnv::standalone` 配默认值。

清单之外，出生还要几样事实（`AgentRuntimeInit`）：这个 agent 的 id、从消息记录重放出来的初始消息、会话级的取消令牌，以及策略与窗口的出生值。主 agent 的出生（`agent/sessions/registry.rs`，经 `create_agent`）：

```rust
AgentRuntime::new(AgentRuntimeInit {
    id: crate::agent::sessions::MAIN_AGENT_ID.to_string(),
    // …context_policy、window、global_policy、user_context：策略与窗口的出生值
    initial_context: viewed,
    scope_cancel: session_cancel.clone(),
    deps,
})
```

权限引擎在 `RuntimeDeps.permission` 而不在出生事实里：它是会话里的主 agent 和子 agent 共享的同一份，用户批过的规则落在同一处，活得和 runtime 一样久。

`AgentRuntime::new` 拿到这些东西后只做两件事：调 `context_factory.create` 造出上下文管理器，从 `scope_cancel` 派一个子令牌给这一轮用。新 runtime 的状态是 `Idle`，队列为空。业务把它放进自己的 `Session`；`Session` 是业务类型，core 里没有它。

子 agent 走同一条路，代码在 `agent/sessions/session/subagents.rs`。同样经 `create_agent`，差别只在 `AssemblyEnv` 与配置的值：`agent_id` 是子 agent 自己的 id，记录器按 agent_id 各一份，权限引擎沿用主 agent 那份，工具名单和窗口上限按子 agent 的配置算。

## core 回头问业务的几件事

`RuntimeDeps` 里写成 `Arc<dyn …>` 的字段，是业务实现的接口。core 跑到相应的地方就回头问一次。每个接口看两段代码：core 定的 trait，业务的实现。

**这一轮用哪个模型。** core 每个 Turn 开头问一次（`wem-agent-core/src/agent/runtime/model_selector.rs`）。Turn 是 Run 里的一段任务，一段做完后队列里还有话就接着开下一段。

```rust
pub trait ModelSelector: Send + Sync {
    /// 这个 agent 这一轮用哪个模型。主 agent 的键是空串（业务知道那是谁）
    fn resolve(&self, agent_id: &str) -> Result<Model, ResolveFailure>;
}
```

业务的 `ConfigSelector` 读配置来回答（`wem-agent/src/agent/endpoints/selector.rs`）：

```rust
impl ModelSelector for ConfigSelector {
    fn resolve(&self, agent_id: &str) -> Result<Model, ResolveFailure> {
        let key = if agent_id.is_empty() { self.main_key.as_str() } else { agent_id };
        let config = self.config_of(key).unwrap_or_default();
        let current = crate::agent::sessions::runtime_config::load(&self.config);
        // …按 agent 点名的模型或默认选择查路由，组装出 Model
    }
}
```

**这一步能用哪些工具。** core 每一步问一次（`wem-agent-core/src/agent/tools/layer/tool_surface.rs`）：

```rust
pub trait ToolSurface: Send + Sync {
    fn names(&self, allowed: &[String], registry: &ToolRegistry) -> Vec<String>;
    fn explain_unknown(&self, _name: &str, _available: &[String]) -> Option<String> { None }
}
```

业务的 `SessionToolSurface` 按主 agent 还是子 agent、按各来源的启用开关来回答（`wem-agent/src/agent/sessions/agent_tools.rs`）：

```rust
fn names(&self, allowed: &[String], registry: &crate::agent::tools::ToolRegistry) -> Vec<String> {
    let all = registry.all_names();
    let enabled = self.enabled_sources.read().unwrap_or_else(|e| e.into_inner());
    // …主 agent 拿全量减回传通道，子 agent 拿正向清单
}
```

**上下文管理器怎么造。** 上下文的拼装、压缩、计量都在业务里实现，core 只要一个工厂，出生时调一次拿回 `Arc<dyn ContextManager>`（`wem-agent-core/src/agent/runtime/context_manager.rs`）：

```rust
pub trait ContextManagerFactory: Send + Sync {
    fn create(&self, init: ContextManagerInit) -> ContextHandle;
}
```

业务的实现把本产品的依赖（文案、环境探针、记录器、配置快照、压缩策略）放进管理器（`wem-agent/src/agent/context/manager.rs`）：

```rust
impl ContextManagerFactory for ContextManagerDeps {
    fn create(&self, init: ContextManagerInit) -> ContextHandle {
        self.clone().born(init)
    }
}
```

`ContextManager` 本身有二十来个方法，全在业务的 `DefaultContextManager` 上实现；core 只在固定的点调它们。

**循环自己说的话。** 催报告、坏调用说明、取消占位这类话，core 只定什么时候说，措辞全在业务（`wem-agent-core/src/agent/prompt_text.rs`，八个方法）。比如子 agent 想结束却没交报告时，core 调 `nudge_stalled`，业务给的话是（`wem-agent/src/agent/sessions/prompt_text.rs`）：

```rust
fn nudge_stalled(&self) -> String {
    "send_to_main required: call it with the complete question, progress update, or result report before finishing this run. If you are waiting on a background command, just end the run — its completion notice will wake you.".to_string()
}
```

**运行统计记在哪。** `StatsSink` 有六个方法（记一步、记 token、记一批工具、记完成、记出错、记取消），业务的 `AgentStats` 是几个原子计数器（`wem-agent/src/agent/stats.rs`）：

```rust
impl StatsSink for AgentStats {
    fn record_step(&self) {
        self.total_steps.fetch_add(1, Ordering::Relaxed);
    }
    // …
}
```

**core 自带的默认值。** 上面 `new` 里填的那几个都是 core 自己的类型，业务不必实现：`MemoryStats` 是内存里的原子计数器（`runtime/stats_sink.rs`）；`MemoryArtifactStore` 把产物留在内存，引用里的 path 是取回的键（`tools/layer/artifact.rs`）；`AllTools` 的工具名单等于注册表全量（`tools/layer/tool_surface.rs`）；`InMemoryRecorder` 把消息、终态与边界留在进程里（`runtime/recorder.rs`）；`ContextProjector` 是内部视图到模型输入的投影（`runtime/provider_input.rs`）；`AgentEventStream` 是事件流（`events/event_stream.rs`），`RuntimeDeps.sink` 就是它，业务只创建它并订阅。`EventSink` 这个 trait 只剩工具执行上下文在用：工具回报进度时调它的 `emit`，构造上下文时 core 把事件流协变成这个 trait 视图交进去。

## 来了一句话：交给 `AgentRuntime::deliver`

现在回到开头那句「修好失败的测试」。daemon 调 `Session::start_chat`（`wem-agent/src/agent/sessions/session/chat.rs`）。调 core 之前，业务先做两件事：把消息拼完整，文本加上附件落盘后的路径；取一个 `WorkLease`，它是一个计数凭据，这一轮没跑完之前会话不许被销毁。然后调 core：

```rust
let outcome = AgentRuntime::deliver(
    &runtime,
    &self.id,
    Delivery {
        input: crate::agent::sessions::inbound_source::InboundSource::User.queued(message, mode),
        request_id: normalized_request_id,
        on_done: None,
        run_lease: Some(run_lease),
        wake: true,
    },
)
.await
.map_err(StartChatError::EventLog)?;
```

`Delivery` 各字段的意思（`wem-agent-core/src/agent/runtime/agent.rs`）：

```rust
pub struct Delivery {
    pub input: crate::agent::inbox::QueuedInput,   // 消息 + 优先级 + 生效时机 + 来源
    pub request_id: Option<String>,                // 用户请求的幂等键，只有用户消息带
    pub on_done: Option<DoneCallback>,             // 这一轮结束的回调，子 agent 回待机时用
    pub run_lease: Option<WorkLease>,              // 真正起轮时交给执行任务持有
    pub wake: bool,                                // false = 只入队不起轮，任务进度报告用
}
```

`deliver` 在一把锁里按顺序做四件事（`AgentRuntime::deliver`）：先查幂等，再写入队账、入队、发「已入队」事件，最后看闲不闲。闲就起一轮，忙就只入队。关键的几行：

```rust
if let Some(request_id) = request_id.as_deref() {
    if rt.is_request_processed(request_id) {
        return Ok(Delivered::AlreadyProcessed);
    }
    if rt.active_request_id() == Some(request_id) {
        return Ok(Delivered::InFlight);
    }
}
// …recorder.enqueued 写入队账（先落盘）、入队、sink.emit(InputQueued)
let start = if !rt.is_busy() && wake {
    // …置 Running、换取消令牌、准备好这一轮
    Some(prepared.spawn())
} else {
    None
};
```

幂等检查和入队放在同一把锁里，原因写在 `AgentRuntime::deliver` 的注释里：调用方若先在外面查一遍、再进来入队，两步之间能插进另一条同 `request_id` 的投递，两边都通过检查，同一条用户消息会入队两遍。

返回值四种，业务只做翻译：

```rust
pub enum Delivered {
    Queued(usize),          // 忙：已入队，括号里是排队的位次
    Started(RunHandle),     // 闲：已起一轮
    InFlight,               // 同一 request_id 正在跑：不入队
    AlreadyProcessed,       // 同一 request_id 处理过了：不入队
}
```

`Started` 和 `InFlight` 什么都不提示，`Queued` 提示已排队，`AlreadyProcessed` 拒绝重复。拼上下文、调模型、执行工具都在 `spawn` 出去的任务里，业务不参与。

## agent 在干什么：读事件流

core 每产生一条更新就调 `sink.emit(AgentUpdate::…)`。`sink` 是业务创建的 `AgentEventStream`，它给每条更新编上序号存进一个环，谁想看就订阅一份（`wem-agent-core/src/agent/events/event_stream.rs`）：

```rust
pub fn subscribe(&self) -> broadcast::Receiver<SequencedUpdate> {
    self.inner.tx.subscribe()
}
```

返回的是 `broadcast::Receiver`：每个订阅者各自读一遍，互不影响。

更新的种类在 `AgentUpdate`（`wem-agent-core/src/agent/events/update.rs`）。一次对话按这个顺序来：`PhaseChanged(准备)` → `ThinkingDelta*` → `TextDelta*` → `ToolCallBegin` → `PermissionRequired`? → `ToolCallEnd` → `PhaseChanged(准备)` … → `Usage` → `RunSettled`。前几种的形状：

```rust
pub enum AgentUpdate {
    TextDelta { text: String },
    ThinkingDelta { text: String },
    InputQueued { id: String, text: String, origin: InputOrigin, delivery: DeliveryTiming },
    InputClaimed { id: String, text: String, origin: InputOrigin },
    ToolCallBegin { id: String, name: String, args: serde_json::Value },
    ToolProgress { call_id: String, text: String },
    // …ToolCallEnd、PermissionRequired、StepProgress、Usage、SystemNotice、UserQuestionRequired、LoopEnd、RunSettled、Error
}
```

会话的通知任务订阅这条流，daemon 再从会话拿同一条流的接收端，把 `AgentUpdate` 投影成线上的 `AgentEvent` 推给客户端。

## 对话怎么落库：实现 `RunRecorder`

core 只知道「发生了一个事实」：模型输出了一段话、一批工具有了结果、几条排队输入被取走了、上下文被压缩或清空或回退了。写到哪、写成什么形状它不知道，所以在固定的点把事实交给 recorder，业务的实现写库，再返回一条要进上下文的消息。循环的事实与上下文管理器的边界走同一个 recorder：`ContextManagerDeps.recorder` 与 `RuntimeDeps.recorder` 是同一个实例，消息记录只有这一条写路径。trait 在 `wem-agent-core/src/agent/runtime/recorder.rs`：

```rust
#[async_trait::async_trait]
pub trait RunRecorder: Send + Sync {
    fn enqueued(&self, id: &str, input: &QueuedInput) -> Result<(), RecorderError>;
    async fn model_output(&self, output: &ModelOutputFact) -> Result<AgentMessage, RecorderError>;
    // …interrupted_output、tool_results、claimed_inputs、notice、run_ended
    async fn boundary(&self, boundary: RecorderBoundary) -> Result<(), RecorderError>;
}
```

边界的形状由内核定（同文件），三种分别对应压缩、清空、回退：

```rust
pub enum RecorderBoundary {
    Compact {
        summary: AgentMessage,
        replaced_messages: usize,
    },
    Clear,
    Rewind {
        target_seq: usize,
        reason: String,
    },
}
```

业务的 `SessionRecorder` 把事实写成 `AgentMessage` 落库，再把同一条消息交回去；边界翻成数据库写命令 `HistoryWrite` 落库（`wem-agent/src/agent/sessions/recorder.rs`）：

```rust
impl RunRecorder for SessionRecorder {
    fn enqueued(&self, id: &str, input: &QueuedInput) -> Result<(), RecorderError> {
        (self.input_persist)(InputCommand::Enqueue {
            id: id.to_string(),
            delivery: input.timing,
            message: input.message.clone(),
        })
        .map_err(RecorderError::Input)
    }

    async fn model_output(&self, output: &ModelOutputFact) -> Result<AgentMessage, RecorderError> {
        let message = output.to_message();
        self.write(HistoryWrite::Message(message.clone()))?;
        Ok(message)
    }
    // …
    async fn boundary(&self, boundary: RecorderBoundary) -> Result<(), RecorderError> {
        self.write(boundary.into())
    }
}
```

`output.to_message()` 是内核的拼法（思考、正文、工具调用按输出顺序落成一条助手消息），三种记录器共用；`boundary.into()` 是 `From<RecorderBoundary> for HistoryWrite`（`wem-agent/src/agent/history.rs`）。

约束是先落盘后返回：方法返回 `Ok` 就承诺事实已经写进库，core 随后才把返回的消息 `append_message` 进上下文。崩溃时不会出现「上下文里有、库里没有」的消息。

## 取消、审批、压缩、派子 agent：直接调用

这几件事不走 `deliver`，业务直接拿 runtime 来调。

**取消这一轮。** runtime 的 `cancel` 字段是一个 `CancellationToken`，调它的 `cancel()` 这一轮就会在下一个检查点停下。会话销毁时对每个成员都调一遍（`wem-agent/src/agent/sessions/session/state.rs`）：

```rust
runtime.lock().await.cancel.cancel();
```

**回答审批。** 模型要用一个需要用户点头的工具时，core 把 `PendingInteraction::Approval { request, reply }` 放进 runtime 的 `pending_interaction` 槽，然后等 `reply`。业务按 `approval_id` 找到那个 runtime，从槽里取出，把决定送进 `reply`（`wem-agent/src/agent/sessions/session/permission.rs`）：

```rust
let matched = matches!(
    rt.pending_interaction.view(),
    Some(PendingInteraction::Approval { request, .. }) if request.approval_id == approval_id
);
// …没匹配就换下一个 runtime；匹配上就从槽里 release() 取出，拿到 reply
if rt.state() == AgentRunState::WaitingForUser {
    rt.set_state(AgentRunState::Running);
}
return reply.send(decision).map_err(|_| ResolvePermissionError::ApprovalChannelClosed);
```

回答提问是同一个套路，入口是 `Session::resolve_question`，槽里换成 `PendingInteraction::Question`。

**手动压缩。** `context_handle()` 返回 `Arc<dyn ContextManager>`，对上下文的操作都经它。压缩要先占住运行位，免得压缩到一半又起一轮：`AgentRuntime::occupy` 在锁内检查忙闲与排队、置 `Running`，交回一个 `RunOccupancy`；压缩做完 `release` 复位，走不到收尾时 Drop 兜底（`wem-agent/src/agent/sessions/session/conversation.rs`）：

```rust
// 拒绝性的检查都放在占运行位之前：被拒绝的请求不碰运行态。
// 压缩模型配了就用快照里造好的接口（与后台压缩同一路由），没配沿用
// 会话当前模型
let current = crate::agent::sessions::runtime_config::load(&self.deps.config);
let provider = match current.compaction_api.clone() {
    Some(api) => api,
    None => { /* …按会话当前模型查路由 */ }
};
let runtime = self.runtime();
// 占住运行位（不发事件）：压缩期间 start_chat 因 Running 拒绝新执行。
// 占位由 RAII 收尾，spawn 出去的任务在压缩里 panic 也不会把会话永久留在 Running
let occupancy = AgentRuntime::occupy(&runtime).await?;
let cm = runtime.lock().await.context_handle();
// …spawn 出去的任务里：cm.compact(provider.as_ref()).await，然后 occupancy.release().await
```

同一个句柄在别的操作里的用法：fork 调 `transferable_messages`，回退和 `/clear` 调 `set_messages` 与 `clear_conversation`。

**派子 agent。** 起一轮分两步：`prepare_run` 准备好但不起跑，业务写完持久记录后调 `commit`：它置 `Running`、起跑（等令牌）、调登记闭包、放行；登记失败则令牌被丢、任务不起跑、运行位复位（`wem-agent/src/agent/sessions/session/subagents.rs`）：

```rust
let prepared_run = AgentRuntime::prepare_run(
    runtime.clone(),
    self.id.clone(),
    Some(self.sub_done_callback(&agent_id)),
    Some(work_lease),
).await;
// …登记活配置、写 agents 表
prepared_run.commit(|run| {
    session.sub_agents.insert(agent_id.clone(), /* AgentEntry，run: Some(run.clone()) */);
    session.signal_metadata();
    Ok::<(), String>(())
}).await?;
```

顺序固定在 `commit` 里：置 `Running` 在登记成员之前，关掉「成员表已见、run 未起」的派发窗口；登记失败时成员表与运行位都不会留下「有成员没任务」的一半。

回到开头那句话：起 agent 时 `RuntimeDeps::new` 打底、盖上产品的字段，调 `AgentRuntime::new`；来一句话时调 `deliver`；它跑起来后订阅 `AgentEventStream`、实现 `RunRecorder`；取消、审批、压缩这些直接拿 runtime 调。core 的代码里没有 `Session`、没有数据库、没有配置文件。
