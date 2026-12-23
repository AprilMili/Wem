# 业务层怎么用 agent core

你在业务层（`wem-agent`）写代码。用户在界面敲了一句「修好失败的测试」，daemon 把这句话交给你（`Session::start_chat`）。你得让一个 agent 把它处理掉，处理的过程中把每一步报回界面，把对话写进数据库。

agent 本身在 `wem-agent-core` 里。它不认识会话、数据库和配置文件，只认识业务交给它的东西。所以业务用 core 就三件事：起 agent 的时候把它要的东西交齐；来一句话的时候交给它；它跑起来以后读它的事件流、替它落库。下面沿着这句话的路径走一遍，每一步都给出仓库里的代码。

下面是一个完整能跑的程序，三步，没有占位字段。它在仓库里是 `wem-rs/crates/wem-agent/examples/hello.rs`，设好环境变量 `WEM_EXAMPLE_API_KEY` 就能 `cargo run -p wem-agent --example hello` 看它回答。这里省略的只有导入：

```rust
// 1. 模型从哪来：一个端点、一个模型。窗口与输出上限必给——预算按它们算，不许默认成某一档
let endpoint = EndpointInfo::new("zhipu", "https://open.bigmodel.cn/api/anthropic", ModelApiKind::AnthropicMessages)
    .key(api_key)
    .model("glm-4.6", 200_000, 16_384);

// 2. 装：模型名必给，端点、工具、系统提示、预算按需。内部填一份 ComponentSet 调 Agent::assemble
// 数据根 = 产物（工具超大输出的落盘文件）的落点，由调用方给
let data_root = std::env::current_dir()?;
let agent = AgentBuilder::new("glm-4.6").endpoint(endpoint).build(&data_root)?;

// 3. 问一句、答一句：句柄内部订阅事件流、投递、拼文字、等这一轮收尾
let reply = agent.prompt("用一句话介绍你自己").await?;
println!("{}", reply.text);
```

后面的章节按这条路展开：第 2 步藏在 `AgentBuilder` 里的东西——组件集与出生档案怎么填；来一句话时 `deliver` 做了什么；它跑起来以后怎么读事件流、替它落库。代码都从仓库原样摘，省略的地方用 `/* … */` 标出。Run 指一次完整的干活：从一句话进来，到 agent 停手。

## 起 agent：组件集 + 出生档案，交给 Agent::assemble

core 跑一轮要做的事不少：调模型、执行工具、拼上下文、报事件。每一样它都只会调接口，接口背后是谁它不知道。所以起 agent 之前，业务要先定下这些接口是谁。这些接口的实现装在 `ComponentSet` 里（`wem-agent-core/src/agent/runtime/component_set.rs`），构造只收三样：

```rust
pub fn new(
    model: Arc<dyn ModelSelector>,                 // 这一轮用哪个模型
    context: Arc<dyn ContextManagerFactory>,      // 上下文管理器怎么造
    prompt: Arc<dyn Prompt>,                       // 模型看得见的每一句话
) -> Self
```

只收这三样，是因为内核按自己的边界给不了它们的默认值。用哪个模型是产品的配置，内核不读配置文件。上下文怎么拼装、怎么压缩、怎么计量是产品的实现：环境块写什么、说明书从哪来、压缩线怎么用，内核只知道在固定的点要问哪几类问题、推哪几份配置。模型看得见的每一句话（循环自己的、拼上下文的、通知的）都是产品文案，内核不带字符串。

其余字段全由内核自己的空实现填。下面是 `new` 的函数体，每一行就是一个默认值（`wem-agent-core/src/agent/runtime/component_set.rs`）：

```rust
Self {
    model,
    context,
    prompt,
    recorder: Arc::new(InMemoryRecorder::default()),
    stats: Arc::new(MemoryStats::default()),
    tools: Arc::new(ToolRegistry::new()),
    artifacts: Arc::new(MemoryArtifactStore::default()),
    hooks: SharedHooks::new(Arc::new(HookEngine::new(Vec::new()))),
    // 空规则集：没有 deny / ask，一切按默认放行
    permission: Arc::new(Mutex::new(PermissionEngine::from_parts(/* … */))),
    execution: Arc::new(ExecutionResources::without_capabilities()),
    // 身份占位：产品按 scope / agent 换成会话的事件流
    sink: Arc::new(AgentEventStream::new("standalone", "main")),
}
```

字段本身长这样（注释略，类型就是业务要交的东西）：

```rust
pub struct ComponentSet {
    pub model: Arc<dyn ModelSelector>,
    pub context: Arc<dyn ContextManagerFactory>,
    pub prompt: Arc<dyn Prompt>,
    pub recorder: Arc<dyn RunRecorder>,
    pub stats: Arc<dyn StatsSink>,
    pub tools: Arc<ToolRegistry>,
    pub artifacts: Arc<dyn ArtifactStore>,
    pub hooks: SharedHooks,
    pub permission: Arc<Mutex<PermissionEngine>>,
    pub execution: Arc<ExecutionResources>,
    pub sink: Arc<AgentEventStream>,
}
```

不算组件的数另装一份 `AgentProfile`（`wem-agent-core/src/agent/runtime/profile.rs`）：身份（id、会话里的关联键、工作目录）、作用域键（这一轮归哪个作用域——收尾按它归属；产品给会话 id，独立使用给 `standalone`，内核不解释它）、单轮预算、窗口上限、允许与拒绝两份工具名单（谁能用哪些工具是出生事实：允许名单 None = 全部，Some = 只给这些；拒绝名单再减一层。内核只做集合运算，不认识角色，也不认识任何工具名）、身份段覆盖、工具声明的软预算（`tool_schema_budget_tokens`，出生事实）、初始消息、用户上下文、作用域取消令牌。压缩配置不进档案：它是上下文管理器自己的（`ContextManagerConfig`，出生时随工厂给，热重载经 `reconfigure` 推）。`Agent::assemble(components, profile)` 出生一个 agent，交回 `Agent` 句柄；`AgentRuntime::new` 是内核内部的，外面不直接构造。

出生档案只有内核这一份，各出生点直接构造它再调 `Agent::assemble`：主 agent 在 `agent/sessions/registry/birth.rs`，子 agent 在 `agent/sessions/session/subagents/spawn.rs`（派发与 fork 共用一条出生路径 `birth_sub_agent`），独立使用在 `assembly/builder.rs`。产品手里能存的两样在 `wem-agent/src/agent/config.rs`：`SessionAgentSettings`（会话级设置：模型、温度、思考档、来源开关、是否全局助手——运行中可改）与 `BirthRecord`（出生事实里能存的那部分：工作目录、预算、身份段、两份工具名单——出生时定下），合成 agents 行 config 列的那段 JSON `AgentRecord`；运行时才知道的（id、作用域、初始消息、取消令牌、用户上下文）与每次出生从产品设置现取的数（上下文额度、工具声明预算）由出生点填进档案。出生检查只有一处：产品的主/子 agent 出生点都调 `agent/sessions/birth_check.rs` 的 `birth_check`，一次查完名单（在册 `assembly::check_registered`，子 agent 另加 `tool_allowlist` 的「拿得到」）、harness 预设、运行环境（`assembly::readiness` 的五项）；独立使用的出生点没有角色与预设，拿在册校验与自检拼。组件集由调用方造齐——`SessionRegistry` 为主 agent 填（`agent/sessions/registry/`）。三样里，模型路由用产品的 `ConfigSelector`（它读逐 agent 的会话级设置表）；上下文管理器工厂是产品的 `ContextManagerDeps`（`SessionDeps::context_factory`，`agent/sessions/session_deps.rs`）：文案、环境探针、配置快照与上下文管理器的配置（`[agent].context`）都在它手里；记录器不在它手里——内核出生时从组件集里经 `ContextShared` 交给管理器。文案就是会话依赖里的那一份：

```rust
Arc::new(ContextManagerDeps {
    prompt: deps.prompt.clone(),
    probe: deps.probe.clone(),
    catalog: deps.catalog.clone(),
    config: load_settings(&deps.settings).context,
})
```

组件集的其余字段，产品按会话填：数据库记录器、会话的事件流、读盘装好的权限引擎、会话依赖里的工具箱 / 执行资源 / 统计 / 钩子 / 产物存储。主 agent 的出生（`agent/sessions/registry/birth.rs`）：

```rust
let mut components = ComponentSet::new(
    Arc::new(ConfigSelector::new(/* 目录快照、会话级设置表、主 agent 键 */)),
    self.deps.context_factory(),
    self.deps.prompt.clone(),
);
components.tools = self.deps.tools.clone();
components.execution = services.resources.clone();
// 主 agent 出生：权限引擎由业务装配（全局 + 文件夹配置在这里加载）
components.permission = Arc::new(Mutex::new(crate::agent::permission::engine_for(
    &working_dir,
)));
components.recorder = recorder;
components.sink = Arc::new(event_tx.clone());
// …stats、hooks、artifacts 同理
// 出生检查：名单（在册；子 agent 另加「拿得到」）、预设、运行环境一次查完。
// 有 Error 就不出生（birth_refusal 把全部 Error 逐条换行一次报出），Warning 留痕
let catalog = crate::agent::catalog::snapshot::load(&self.deps.catalog);
let findings = birth_check(&BirthCheckInput {
    kind: BirthKind::Session,
    registry: &self.deps.tools,
    catalog: &catalog,
    allowed_tools: allowed_tools.as_deref(),
    denied_tools: &denied_tools,
    harness: None,
    settings: &settings,
    working_dir: &working_dir,
});
if let Some(error) = birth_refusal(&findings) {
    return Err(error);
}
// 出生档案直接在出生点构造：登记行里的出生事实 + 运行时才知道的那几样 + 产品设置里的数
let main_agent = Agent::assemble(
    components,
    AgentProfile {
        id: MAIN_AGENT_ID.to_string(),
        agent_id: None,
        // 这一轮归哪个作用域：产品给会话 id，收尾按它归属
        scope_id: id.clone(),
        working_dir,
        budget_tokens,
        context_max_tokens: product.context_limits.max_tokens_for(AgentKind::Main),
        tool_schema_budget_tokens: product.tool_schema_budget_tokens,
        initial_context: viewed,
        user_context: UserContext::default(),
        scope_cancel: session_cancel.clone(),
        // 谁能用哪些工具是出生事实：主 agent 全量（None）减回传通道，
        // 名单随登记行来（create_session 在出生点补上回传通道）
        allowed_tools: None,
        denied_tools: vec![tool_allowlist::RETURN_CHANNEL.to_string()],
        system_prompt_override,
    },
);
let main_runtime = main_agent.runtime().clone();
```

权限引擎在 `ComponentSet.permission` 而不在出生档案里：它是会话里的主 agent 和子 agent 共享的同一份，用户批过的规则落在同一处，活得和 runtime 一样久。

`create_session` 收的 `AgentRecord` 由 daemon 从 `sessions.create` 的请求翻来（`api/wire/projection/inbound/session.rs`）：`model` / `temperature` / `thinking` / `enabled_sources` / `global` 进会话级设置，`system_prompt` / `folder` / `allowed_tools` 进出生事实；预算没给就取 `[agent].budget_tokens`。

`Agent::assemble` 拿到这些东西后只做两件事：调 `context.create` 造出上下文管理器，从 `scope_cancel` 派一个子令牌给这一轮用。新 runtime 的状态是 `Idle`，队列为空。业务把运行时放进自己的 `Session`；`Session` 是业务类型，core 里没有它。

子 agent 走同一条路，代码在 `agent/sessions/session/subagents/spawn.rs`。组件集由 `sub_components` 填：与主 agent 共享工具箱、执行资源、统计、文案、钩子、产物存储与权限引擎，只换记录器、事件流与模型路由；额度按子 agent 的档算。复制出来的子 agent（fork）把父 agent 此刻的消息账（修复配对后）、生效策略与用户上下文放进出生档案，一次出生就带上全部上下文。

装好的 agent 在运行中可以换组件（`Agent::replace_components_with`，`set_model` 是它的糖）：每个 Turn 开始拍一张组件集快照，文案、钩子在下一个 Turn 生效（模型是每步向选择器现问的，产品的 `/model` 从下一个 Step 就生效；`Agent::set_model` 换的是组件集里的选择器，仍等下一个 Turn）；记录器、事件流、统计绑定 agent 的身份与账本，上下文管理器整轮持有，这四样只能在空闲时换——换上下文工厂时旧管理器的有效消息原样带到新管理器。工具箱不冻在快照里：注册表是同一个对象，内部可变（MCP 连上、来源开关），每个 step 边界按出生名单重新解析。没有产品的调用方用 `standalone(模型名, 端点)` 取一份默认组件集，改字段后直接构造 `AgentProfile` 调 `Agent::assemble`（名单先过 `assembly::check_registered`）；`AgentBuilder` 把最常见的几项收成链式写法（都在 `wem-agent/src/agent/assembly/`）。

### 出生检查与名册自检：`sessions::birth_check`、`assembly::readiness`

出生点在造 agent 之前调一次 `birth_check(&BirthCheckInput { kind, registry, catalog, allowed_tools, denied_tools, harness, settings, working_dir })`（`wem-agent/src/agent/sessions/birth_check.rs`），一次查完三类：工具名单（在册、子 agent 另加「拿得到」）、harness 预设（给了就查）、运行环境五项。拿回一组 `Finding { level, message }`：`Error` 拒出生——出生点用 `birth_refusal` 把全部 Error 逐条换行一次报出；`Warning` 照常出生，`warn_findings` 留一条 warn。运行环境五项与名册的自检 `readiness(&settings, &working_dir, &tools, &catalog)`（`wem-agent/src/agent/assembly/readiness.rs`）共用同一份：模型与思考档看会话级设置，工作目录是出生事实（活着的成员从运行时读，休眠的从登记行读）。`Error` 是跑不起来，`Warning` 是跑得起来、第一次用到那一块才会碰壁。每项检查各是一个小函数，加一项就加一个函数：

| 检查 | 判据 | 档位 | message |
| --- | --- | --- | --- |
| 模型 | `Catalog::resolve(settings.model)` 解不出来 | Error（会话出生是 Warning：拒了就把用户锁在 /model 外；名册上仍是 Error） | 目录那句原文（点名模型与可用清单） |
| 凭据 | 这一轮可能用到的每一家端点（路由的候选逐家，`Catalog::selection_endpoints`）`credential().available()` 不过 | Warning | 点名端点与环境变量；明文与 env_key 都没写 = 不要鉴权，不算缺 |
| 思考档 | 显式设的档（会话、模型、端点）被模型夹到别的档；全局默认被适配不算 | Warning | 点名模型、它支持哪些、请求的哪一档、实际按哪一档 |
| 工作目录 | 出生事实里的 `working_dir` 不是目录 | Warning | 点名路径：shell 与文件工具第一次调用就会失败 |
| 工具来源 | 工具箱的 `source_failures()` 非空 | Warning | 一个来源一条：工具来源 X 没连上：原因 |

五项都现算、不缓存（内存判断加一次 stat）——它们说的是此刻的事实，roster 每次推送都重算。不做真发请求、试钩子、压缩模型（注册期已校验）。

两个出口：出生点（主 agent `registry/birth.rs`、派发 `subagents/spawn.rs`、fork `subagents/fork.rs`、唤醒 `subagents/delivery.rs`、独立使用 `assembly/builder.rs`）调 `warn_findings`，一次出生一条 warn 带上这个 agent 的全部发现；roster 每行带同一份五项（`Session::readiness_of`，线上是 `RosterEntryView.readiness`，任务行恒空）。

## core 回头问业务的几件事

`ComponentSet` 里写成 `Arc<dyn …>` 的字段，是业务实现的接口。core 跑到相应的地方就回头问一次。每个接口看两段代码：core 定的 trait，业务的实现。

**这一轮用哪个模型。** core 每个 Step 开头问一次（`wem-agent-core/src/agent/runtime/model_selector.rs`）。Turn 是 Run 里的一段任务，一段做完后队列里还有话就接着开下一段；模型不等 Turn，每个 Step 都重新问。

```rust
pub trait ModelSelector: Send + Sync {
    /// 这个 agent 这一轮用哪个模型。主 agent 的键是空串（业务知道那是谁）
    fn resolve(&self, agent_id: &str) -> Result<Model, ResolveFailure>;
}
```

业务的 `ConfigSelector` 读配置来回答（`wem-agent/src/agent/sessions/model_selector.rs`）：

```rust
impl ModelSelector for ConfigSelector {
    fn resolve(&self, agent_id: &str) -> Result<Model, ResolveFailure> {
        let key = if agent_id.is_empty() { self.main_key.as_str() } else { agent_id };
        let settings = self.settings_of(key).unwrap_or_default();
        let current = crate::agent::catalog::snapshot::load(&self.catalog);
        // …按 agent 点名的模型或默认选择查路由，组装出 Model
    }
}
```

**这一步能用哪些工具。** 这一个口不问业务：谁能用哪些工具是出生事实，装配方在出生档案里交两份名单（`wem-agent-core/src/agent/runtime/profile.rs`）：

```rust
/// 允许名单：None = 全部（主 agent），Some = 只给这些（子 agent 由产品算好）
pub allowed_tools: Option<Vec<String>>,
/// 拒绝名单：允许名单之内的也拿不到（主 agent 用它排除 send_to_main）
pub denied_tools: Vec<String>,
```

内核每个 step 边界按它和注册表当时的来源状态拉一份工具集（`AgentToolSet::resolve`，`wem-agent-core/src/agent/tools/layer/agent_tool_set.rs`）：候选 = 允许名单（None 取全量）别名归一后 ∩ 在册 ∧ 来源允许（无来源 / 核心 / 已启用 / 被名单点名）− 拒绝名单；可选来源仍按 schema 预算决定进不进。产品只算名单：主 agent 的名单随登记行来——`create_session` 给全量减回传通道并落库，`registry/birth.rs` 照它出生；子 agent 在 `sessions/tool_allowlist.rs`——清单 ∩ 注册表，按派发方点名的工具收窄，并上回传通道，定稿的名单落进子 agent 的登记行（休眠唤醒照它重建，只校验在册）；派发方点名的每个工具都必须在册且子 agent 拿得到，否则出生报错点名。

**上下文管理器怎么造。** 上下文的拼装、压缩、计量都在业务里实现，core 只要一个工厂，出生时调一次拿回 `Arc<dyn ContextManager>`（`wem-agent-core/src/agent/runtime/context_manager.rs`）。出生时内核交出两样：初始消息与作用域令牌（`ContextManagerInit`），与从组件集里取的记录器（`ContextShared`）——消息记录只有这一条写路径，由结构保证：

```rust
pub trait ContextManagerFactory: Send + Sync {
    fn create(&self, init: ContextManagerInit, shared: ContextShared) -> ContextHandle;
}
```

业务的实现把本产品的依赖（文案、环境探针、配置快照、上下文管理器的配置）放进管理器（`wem-agent/src/agent/context/manager.rs`）：

```rust
impl ContextManagerFactory for ContextManagerDeps {
    fn create(&self, init: ContextManagerInit, shared: ContextShared) -> ContextHandle {
        self.clone().born(init, shared)
    }
}
```

`ContextManager` 本身有二十来个方法，全在业务的 `DefaultContextManager` 上实现；core 只在固定的点调它们。

**模型看得见的每一句话。** 坏调用说明、取消占位、Stop hook 拒绝、预算用完、工具集变化、未知工具名、身份段、环境块、摘要指令、各类通知——core 只定什么时候说，措辞全在业务。出口只有一个 trait、一个方法（`wem-agent-core/src/agent/runtime/prompt_text.rs`）：core 带着事实问 `text(PromptText::…)`，业务 match 穷尽每一个变体。比如工具调用结构坏掉整批丢弃时，core 调 `text(PromptText::ToolCallsIncomplete { errors })`，业务那一句是（`wem-agent/src/agent/prompt/default.rs`）：

```rust
impl Prompt for DefaultPrompt {
    fn text(&self, text: PromptText<'_>) -> String {
        match text {
            PromptText::ToolCallsIncomplete { errors } => format!(
                "上一条工具调用不完整，已整批丢弃且没有执行任何工具：{errors}。请重新发起调用；一次只调用一个工具，并确保参数是完整的 JSON 对象。"
            ),
            // … 其余变体各一句
        }
    }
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

**core 自带的默认值。** `ComponentSet::new` 填的几个都是 core 自己的空实现，业务不必实现：`InMemoryRecorder` 把消息、终态与边界留在进程里（`runtime/recorder.rs`）；`MemoryStats` 是内存里的原子计数器（`runtime/stats_sink.rs`）；空的 `ToolRegistry`（一个工具都没注册，`tools/layer/tool_registry.rs`）；`MemoryArtifactStore` 把产物留在内存，引用里的 path 是取回的键（`tools/layer/artifact_store.rs`）；空的 `SharedHooks`（没有钩子，`hook/shared.rs`）；空规则集的 `PermissionEngine`（没有 deny / ask，一切按默认放行，`permission/engine.rs`）；`ExecutionResources::without_capabilities`（没有产品能力包，`runtime/resources.rs`）；`AgentEventStream::new("standalone", "main")`（事件流，`events/event_stream.rs`），业务只创建自己的那一份并订阅。空实现只有一个用途：让骨架自己能实例化、能测，产品按需换掉。工具回报进度直接经执行上下文的 `progress`（`ToolContext.progress`，就是本 agent 的事件流）发出。

## 来了一句话：交给 `AgentRuntime::deliver`

现在回到开头那句「修好失败的测试」。daemon 调 `Session::start_chat`（`wem-agent/src/agent/sessions/session/chat.rs`）。调 core 之前，业务先做两件事：把消息拼完整，文本加上附件落盘后的路径；取一个 `WorkLease`，它是一个计数凭据，这一轮没跑完之前会话不许被销毁。然后调 core：

```rust
let outcome = AgentRuntime::deliver(
    &runtime,
    Delivery {
        input: crate::agent::sessions::inbound_source::InboundSource::User.queued(message, mode),
        request_id: normalized_request_id,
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
    pub run_lease: Option<WorkLease>,              // 真正起轮时交给执行任务持有
    pub wake: bool,                                // false = 只入队不起轮，任务进度报告用
}
```

这里没有「跑完之后的回调」。一轮结束只有 `RunSettled` 一个出口，在事件流上；要在一轮结束后做事的业务订阅事件流。`wem-agent` 的子 agent 收尾就是这么做的（`agent/sessions/session/subagents/observe.rs`）。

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

更新的种类在 `AgentUpdate`（`wem-agent-core/src/agent/events/update.rs`）。一次对话按这个顺序来：`PhaseChanged(准备)` → `Retry`*（问模型失败时的退避等待）→ `ThinkingDelta*` → `TextDelta*` → `ToolCallBegin` → `PermissionRequired`? → `ToolCallEnd` → `PhaseChanged(准备)` … → `UsageReported` → `RunSettled`；每步组装后先有一条只带代数的 `ContextChanged`。前几种的形状：

```rust
pub enum AgentUpdate {
    TextDelta { text: String },
    ThinkingDelta { text: String },
    InputQueued { id: String, text: String, origin: InputOrigin, delivery: DeliveryTiming },
    InputClaimed { id: String, text: String, origin: InputOrigin },
    ToolCallBegin { id: String, name: String, args: serde_json::Value },
    ToolProgress { call_id: String, text: String },
    // …ToolCallEnd、PermissionRequired、StepProgress、Retry、UsageReported、ContextChanged、SystemNotice、UserQuestionRequired、LoopEnd、RunSettled、Error
}
```

会话的通知任务订阅这条流，daemon 再从会话拿同一条流的接收端，把 `AgentUpdate` 投影成线上的 `AgentEvent` 推给客户端。

## 对话怎么落库：实现 `RunRecorder`

core 只知道「发生了一个事实」：模型输出了一段话、一批工具有了结果、几条排队输入被取走了、上下文被压缩或清空或回退了。写到哪、写成什么形状它不知道，所以在固定的点把事实交给 recorder，业务的实现写库，再返回一条要进上下文的消息。循环的事实与上下文管理器的边界走同一个 recorder：`ContextManagerDeps.recorder` 与 `ComponentSet.recorder` 是同一个实例，消息记录只有这一条写路径。trait 在 `wem-agent-core/src/agent/runtime/recorder.rs`：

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

业务的 `SessionRecorder` 把事实写成 `AgentMessage` 落库，再把同一条消息交回去；边界翻成数据库写命令 `HistoryWrite` 落库（`wem-agent/src/agent/storage/recorder.rs`）：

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

`output.to_message()` 是内核的拼法（思考、正文、工具调用按输出顺序落成一条助手消息），三种记录器共用；`boundary.into()` 是 `From<RecorderBoundary> for HistoryWrite`（`wem-agent/src/agent/storage/history.rs`）。

约束是先落盘后返回：方法返回 `Ok` 就承诺事实已经写进库，core 随后才把返回的消息 `append_message` 进上下文。崩溃时不会出现「上下文里有、库里没有」的消息。

## 取消、审批、压缩、派子 agent：不经 deliver

这几件事不走 `deliver`。审批与提问的回执是内核方法，会话层只负责按 approval_id 找到挂起的那个成员；取消、压缩、派子 agent 业务直接拿 runtime 来调。

**取消这一轮。** runtime 的 `cancel` 字段是一个 `CancellationToken`，调它的 `cancel()` 这一轮就会在下一个检查点停下。会话销毁时对每个成员都调一遍（`wem-agent/src/agent/sessions/session/state.rs`）：

```rust
runtime.lock().await.cancel.cancel();
```

**回答审批。** 模型要用一个需要用户点头的工具时，core 把 `PendingInteraction::Approval { request, reply }` 放进 runtime 的 `pending_interaction` 槽，然后等 `reply`。命中、取槽、运行态复位、送回执四步收在内核的 `AgentRuntime::resolve_approval`（`wem-agent-core/src/agent/runtime/interaction_slot.rs`）：只命中 approval_id 完全相等的审批槽，没命中报 `InteractionError::NoPendingApproval`，等待端已关报 `ChannelClosed`，别人的槽不动。业务按 `approval_id` 找到那个 runtime——主 agent 排最前，其余按成员表——逐个调它，把内核的错误翻成会话的对外错误（`wem-agent/src/agent/sessions/session/session_interaction.rs`）：

```rust
for runtime in runtimes {
    let mut rt = runtime.lock().await;
    match rt.resolve_approval(approval_id, decision.clone()) {
        Ok(()) => return Ok(()),
        Err(InteractionError::NoPendingApproval) => continue,
        Err(error) => return Err(error.into()),
    }
}
Err(ResolvePermissionError::NoPendingApproval)
```

回答提问是同一个套路，入口是 `Session::resolve_question`，内核方法是 `AgentRuntime::resolve_question`：只看提问槽；结束原因是「放弃」时送不出去不算错（等待端已不在，它本来就按放弃收尾），作答送不出去才报。没有会话的调用方走句柄：`agent.resolve_permission(…)`、`agent.resolve_question(…)`、`agent.set_user_context(…)`，锁收在方法里。

**手动压缩。** `context_handle()` 返回 `Arc<dyn ContextManager>`，对上下文的操作都经它。压缩要先占住运行位，免得压缩到一半又起一轮：`AgentRuntime::occupy` 在锁内检查忙闲与排队、置 `Running`，交回一个 `RunOccupancy`；压缩做完 `release` 复位，走不到收尾时 Drop 兜底（`wem-agent/src/agent/sessions/session/conversation.rs`）：

```rust
// 拒绝性的检查都放在占运行位之前：被拒绝的请求不碰运行态。
// 压缩模型配了就用快照里造好的接口（与后台压缩同一路由），没配沿用
// 会话当前模型
let current = crate::agent::catalog::snapshot::load(&self.deps.catalog);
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

同一个句柄在别的操作里的用法：fork 调 `messages` 取账、自己修复配对；回退和 `/clear` 调 `replace_all` 与 `clear`。

**派子 agent。** 起一轮分两步：`prepare_run` 准备好但不起跑，业务写完持久记录后调 `commit`：它置 `Running`、起跑（等令牌）、调登记闭包、放行；登记失败则令牌被丢、任务不起跑、运行位复位（`wem-agent/src/agent/sessions/session/subagents/spawn.rs`）：

```rust
let prepared_run = AgentRuntime::prepare_run(runtime.clone(), Some(work_lease)).await;
// …登记活配置、写 agents 表
prepared_run
    .commit(|| {
        self.register_member(agent_id.clone(), /* AgentEntry，runtime: Some(runtime.clone()) */);
        self.signal_metadata();
        Ok::<(), String>(())
    })
    .await?;
```

顺序固定在 `commit` 里：置 `Running` 在登记成员之前，关掉「成员表已见、run 未起」的派发窗口；登记失败时成员表与运行位都不会留下「有成员没任务」的一半。

回到开头那句话：起 agent 时 `ComponentSet::new` 打底、盖上产品的字段，连同出生档案调 `Agent::assemble`；来一句话时调 `deliver`；它跑起来后订阅 `AgentEventStream`、实现 `RunRecorder`；取消、压缩这些直接拿 runtime 调，审批与提问的回执经内核方法。core 的代码里没有 `Session`、没有数据库、没有配置文件。
