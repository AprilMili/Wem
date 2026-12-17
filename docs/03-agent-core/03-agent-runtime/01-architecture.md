# Agent 内核：一次 Run 怎样完成

用户在会话里输入“修好失败的测试”。Session 先完成消息入口处理：确认会话没有关闭，复制附件并构造完整消息，处理 `request_id` 幂等；普通用户消息交给主 Agent，系统通知按发起 Agent 分流。主 Agent 当前空闲时接受这条消息，启动一次 Run；忙碌时先把消息记入队列。

Run 开始后，主 Agent 的 `AgentRuntime` 创建 `AgentLoop`。循环先组装模型输入，再等待模型流式返回。模型要求读文件和运行测试时，循环执行工具、写入结果，然后回到下一次模型调用；模型给出最终回答且没有后续消息时，Run 落定，Session 回到空闲。

## 1. AgentRuntime 在系统里的位置

Session 保存一段对话的范围、成员和会话级资源。每个成员由 `AgentEntry` 表示；主 Agent 和处于可执行状态的子 Agent 各自持有 `AgentRuntime`。`AgentRuntime` 执行单个 Agent 的工作，每次 Run 再创建一个 `AgentLoop`。

这三个类型的家不在同一层：`AgentRuntime` 与 `AgentLoop` 是内核（wem-agent-core 的 `agent/runtime/`），`AgentEntry` 与 Session 是业务（wem-agent 的 `agent/sessions/`）。业务把执行需要的一切装成 `RuntimeDeps` 交给内核，内核从此不认识会话，也不认识「主」和「子」——主 agent 与子 agent 在内核里是同一个类型、走同一条构造，差别全在业务装进去的参数里。

```mermaid
flowchart TB
    manager["SessionRegistry<br/>会话集合与装配"]
    session["Session<br/>对话范围与成员"]
    main["AgentEntry<br/>主 Agent 身份"]
    sub["AgentEntry<br/>子 Agent 身份"]
    main_rt["AgentRuntime<br/>主 Agent 执行现场"]
    sub_rt["AgentRuntime<br/>子 Agent 执行现场"]
    loop_["AgentLoop<br/>一次 Run 的执行体"]
    context["ContextManager<br/>上下文组装、压缩与计量"]
    permission["PermissionEngine<br/>工具权限判定"]
    execution["ExecutionResources<br/>任务、进程、后台执行、文件追踪"]
    deps["SessionDeps<br/>模型注册表、工具池、Hooks、统计"]

    manager --> session
    session --> main
    session --> sub
    main --> main_rt
    sub -.->|"休眠时释放"| sub_rt
    main_rt --> context
    main_rt --> permission
    main_rt --> loop_
    sub_rt --> context
    sub_rt --> permission
    sub_rt --> loop_
    session --> execution
    session --> deps
```

`AgentRuntime` 保存一个 Agent 跨 Run 仍然存在的执行状态：

```rust
pub struct AgentRuntime {
    pub id: String,
    pub context_policy: Option<ContextPolicy>,
    pub permission: Arc<Mutex<PermissionEngine>>,
    pub context_manager: Arc<Mutex<ContextManager>>,
    state: AgentRunState,
    pub pending_interaction: InteractionSlot,
    pub pending: VecDeque<PendingMessage>,
    pub cancel: CancellationToken,
    pub scope_cancel: CancellationToken,
    pub run_generation: u64,
    deps: RuntimeDeps,
}
```

`id` 在会话内唯一，是业务分配的身份字符串（主 Agent 由业务固定用 `main`）。**这里没有 `kind`、没有 `parent`**：谁是主、谁是谁派的、一个会话只许一个主，都是会话域的事实，住在业务的 `AgentKind` / 成员表里；内核只看 `RuntimeDeps.agent_id`——None 表示「业务说的那个主 agent」，带 id 的那些收尾前要把报告交回去。

这里没有 `AgentConfig`。模型、采样、工作目录、工具范围、身份覆盖这些产品配置全在业务侧，装配时被拆成 `RuntimeDeps` 里的那几个逐 agent 参数；内核留下的只有 `context_policy`——会话级上下文策略覆盖（None = 用全局默认），因为压缩与热区判据是内核对外的唯一一面。上下文额度也一样：业务按角色挑出该用的那个上限（`AgentKind` → `ContextLimits::max_tokens_for`），交进来的是一个数（`RuntimeDeps.context_max_tokens`），内核只拿它与模型窗口取小。

`permission` 和 `context_manager` 是每个 Agent 独立的执行服务。ContextManager 跨 Run 保留有效消息视图、压缩状态和 token 计量，新 AgentLoop 直接复用。`state` 描述当前 Run；`pending_interaction` 只放一个审批或提问，因为客户端同一时刻只处理一个用户交互；`pending` 保存忙碌期间到达的消息。`cancel` 是轮级令牌，只取消当前 Run；`scope_cancel` 是作用域级令牌，整段 Session 销毁时取消所有后代工作（后台压缩这类维护任务挂在它上面，轮级 abort 不带走它们）。`run_generation` 防止上一轮迟到的收尾覆盖新一轮状态。

`deps` 是 `RuntimeDeps`：一半是注入的接口，一半是逐 agent 的参数（全表见 `01-harness` 一篇）。几个关键的：`agent_id` 说这是哪个 agent（None = 主），`context_max_tokens` 是业务算好的上下文上限，`router` 回答这一轮用哪个模型、配哪个 provider，`globals` 给钩子集合，`prompt` 给模型可见的每一句话，`surface` 给这一步的工具名单，`compaction` 给压缩判据，`transform` 给压缩的三个触点，`projector` 把内部条目翻成模型输入，`sink` 收事件，`probe` 采环境事实，`artifact_store` 与 `edit_snapshots` 决定产物和编辑快照存哪，`persist_fn` 与 `input_persist_fn` 把消息事实和输入队列写进账本。Runtime 用这些依赖创建 AgentLoop；Loop 只需要作用域关联键和 agent id 寻址，不需要反向持有 Session。

两条出路的性质不同：`persist_fn` 把消息事实写入 `AgentMessageLog`，`sink` 只发当前过程的增量事件。客户端从事件流看到正在生成的文本，下一次 Step 从 ContextManager 读取已经持久化的消息。两条路径分开后，逐字输出不会写成一串历史记录，恢复时也有完整事实可读。事件出口的实现要把账本落盘办完才返回——返回得早了断电会少一条。

装配只有一处：`SessionDeps::runtime_deps`。业务在这一步先按 `role_of(agent_id)` 算出角色该有的两样东西——上下文上限（`ContextLimits` 里取主还是取子）与工具面（`SessionToolSurface` 构造时就把角色定下来，交出去的名单里不再有角色这一维）——再把 `Catalog`（模型名 → `ModelApi` 模板）包成 `ModelRouter`、把 `HookEngine` 包成 `RuntimeGlobals`、把文案实现、探针、存储、持久化回调和逐 agent 参数一起装进去。`ToolRegistry` 保存已注册的工具条目，`AgentStats` 累计步骤、token 和工具调用统计。`ContextManager` 在每个 Step 从这些依赖里取当前快照。

主 Agent 和子 Agent 使用同一个 `AgentRuntime` 类型，内核也不为它们分叉。谁跟随 Session 建立销毁、谁能在空闲后被释放再从配置和消息历史重建，是会话域的规矩（`AgentEntry`）；权限共用会话那一份引擎，工具范围由业务交上来的名单说话，能不能继续派发由业务给的工具集与角色规则说话——三样都不需要内核认识「角色」。

### 1.1 Run、Turn、Loop 和 Step

这四个词对应不同的边界：

| 名称 | 起点和终点 | 对应对象 |
| --- | --- | --- |
| Run | Runtime 空闲时由 `deliver` 启动 Loop，到 `RunSettled` 为止 | `AgentRuntime` 的当前执行状态 |
| Turn | 一组输入从模型开始处理，到该组不再要求工具；一个 Run 可以包含多个 Turn | `Turn`（由 `ModelRouter::resolve` 回的 `TurnModel` 解出） |
| Loop | 一次 Run 内的循环执行实例 | `AgentLoop` |
| Step | 一次模型调用及其要求的全部工具执行 | `StepInput`、`ModelOutput` |

Run 是一次完整执行。忙碌期间排队的消息可以并入当前 Run，所以一个 Run 可能处理多组用户输入。

Turn 是模型路由的冻结边界。Turn 开始时向 `ModelRouter` 问一次路线：`resolve(agent_id)` 回一个 `TurnModel`（端点、模型名、模型接口、模型能力），再与业务给的 `context_max_tokens` 取小，冻成本轮的一份 `Turn` 快照；这个 Turn 的所有 Step 共用同一份配置。后续输入在同一 Run 中形成新 Turn 时会重新问一次，因此切换模型或思考档位从下一个 Turn 生效，不会把同一个 Step 的上下文与请求协议中途换轨。路线解析失败时仍拿到一份 `RouteFailure`（请求的模型名、它声明的窗口、失败原因）——组装照走，生成入口再报明确的模型路由错误。

Loop 是实现 Run 的循环对象，每次 Run 创建一个。它持有本 Run 的取消令牌、事件发送端和本 Step 的上下文快照。

Step 是模型一次决策。一次 Step 从准备上下文开始，到该次响应要求的工具全部执行并写入历史为止。模型没有要求工具时，这个 Step 同时接近本轮 Turn 的终点。

## 2. 一条输入怎样进入 Run

Session 的入口检查只处理消息能否进入这段对话：先取得工作租约，确认会话没有在关闭或销毁；再把文本和附件构造成完整 `Message`，附件复制到会话数据目录，文本和有效附件都为空时直接忽略；最后规范化并检查 `request_id`，避免同一次客户端重试启动两轮执行。入口检查完成后，消息统一进入 `AgentRuntime::deliver`。判忙闲、排队和启动 Run 都在这里完成。

```mermaid
sequenceDiagram
    participant C as 客户端
    participant S as Session
    participant R as AgentRuntime
    participant L as AgentLoop
    participant P as Provider
    participant T as Tool

    C->>S: 用户消息与 request_id
    S->>S: 取工作租约 / 物化附件 / request_id 幂等
    S->>S: 普通用户消息路由给主 Agent
    S->>R: deliver(message, timing)
    alt Agent 空闲
        R->>R: state = Running<br/>run_generation += 1
        R->>L: 创建本次 Run 的 AgentLoop
    else Agent 正在运行或等待用户
        R-->>C: InputQueued(排队位置)
    end

    loop Run 内的每个 Step
        L->>L: prepare_step
        L->>P: 请求流式生成
        P-->>L: 文本、思考、工具调用
        opt 模型要求工具
            L->>T: 执行工具批次
            T-->>L: ToolResult
        end
    end

    L-->>C: RunSettled
```

### 2.1 忙碌时排队

`AgentRuntime` 只把 `Running` 和 `WaitingForUser` 视为忙碌。此时新消息写入 `pending`，同时通过输入持久化回调写入输入账本，并广播 `InputQueued`。

队列条目带两种投递时机：

- `NextStep`：在下一个 Step 组装之前进入历史，适合用户在模型继续调用工具前追加约束。
- `NextTurn`：等模型本轮不再要求工具时进入历史，适合追加下一件任务。

Run 开始时先排空队列中更早积压的 `NextStep`，再写入触发本次 Run 的消息。循环每进入一个 Step 前再次领取 `NextStep`。模型给出不带工具调用的回答后，运行领取 `NextTurn`；队列非空时继续同一个 Run，并重新生成 `TurnModel`。

`request_id` 用于用户消息幂等。请求真正启动新 Run 时记入 `active_request_id`，收尾后移入近期去重窗口；重发已处理的 id 不会再启动一轮。

### 2.2 空闲时启动

Session 先检查 `request_id` 是否正在处理或已经处理过，再把用户消息交给 `deliver`。Runtime 空闲且允许唤醒时，`deliver` 在同一把锁内完成以下动作：

1. 把更早的排队输入提前到 `NextStep`，保持原有先后顺序。
2. 将状态改为 `Running`，执行代数加一。
3. 记录本次请求的幂等键。
4. 从 `scope_cancel` 派生一个新的轮级取消令牌。
5. 用当前 Runtime 的 `RuntimeDeps`（其中的执行资源、事件出口与持久化回调）创建本轮的执行门与 `AgentLoop`。

执行任务接管 Session 的工作租约，直到 Loop 和完成回调都退出。冷却或销毁会话必须等待这项租约释放。

### 2.3 触发输入由队列投递

用户输入只有一个入口：`deliver` 把它写进待投递队列（`InputQueued`）。Loop 起步时排空队列里更早积压的条目，逐条写日志并销账（`InputClaimed`），同时写入该 Agent 的消息历史，状态置为 `Running`，然后解析第一个 `TurnModel`。子 Agent 的任务指令随出生上下文（`initial_context`）直接落历史；唤醒类事件（子 Agent 落定通知、后台命令完成）只负责让队列里的条目有 Loop 可投递。

`AgentLoop::run` 因此不接收「首条消息」参数。同一份输入有第二个入口时，排序、落账与 Hook 的处理迟早有一处落后于另一处。

## 3. 一个 Step 怎样执行

一次 Step 的骨架如下：

```mermaid
flowchart TB
    boundary["Step 边界<br/>领取 NextStep 输入"]
    prepare["prepare_step<br/>冻结 TurnModel 与 ModelContext"]
    generate["generate_model_output<br/>流式解析 ModelOutput"]
    tools{"模型要求工具？"}
    execute["execute_tools<br/>权限、并发、结果整形"]
    persist_tool["写入 ToolResult<br/>广播 ToolCallEnd"]
    queue{"存在 NextTurn 输入？"}
    stop["Stop Hook 判定"]
    settle["RunSettled"]

    boundary --> prepare
    prepare --> generate
    generate --> tools
    tools -->|"是"| execute
    execute --> persist_tool
    persist_tool --> boundary
    tools -->|"否"| queue
    queue -->|"是"| prepare
    queue -->|"否"| stop
    stop -->|"放行"| settle
    stop -->|"拒绝且未超限"| prepare
```

### 3.1 准备本 Step 的输入

`prepare_step` 从本轮 `Turn` 快照取模型、Provider 和上下文额度，再调用 `ContextManager` 组装本次模型输入。本 agent 的逐项参数（`working_dir`、工具白名单、身份覆盖）在 `RuntimeDeps` 里，组装请求只是把它们抄给 ContextManager——那一步不认识 agent 配置，也不认识会话。

`ContextManager` 生成 `ModelContext`。system 与工具声明是它的两个字段，环境项与消息项是按实际请求顺序排的条目列表：

```text
system 字段（身份、规则、工具指南、文件夹说明书）
tool_set 字段（本 Step 完整工具声明）
Runtime / Hook 等环境内容
当前有效消息列表
```

system 与工具声明不做成条目：它们恒在、结构上必然唯一，位置不是条目顺序的事（从前靠一条运行期校验逐条查「第一个是不是 System、第二个是不是 ToolSet」，那是把类型能保证的事写成了校验）。工具声明与执行集合在这一步冻结为 `AgentToolSet`。模型看到的声明和随后执行的工具来自同一份快照，避免同一 Step 中途安装或卸载工具造成声明与实际能力不一致。

本步给哪些工具由业务的 `ToolSurface` 决定：`names(allowed, registry)` 只收白名单与注册表，**不收角色**——角色是业务在构造工具面时就定下来的事（`SessionToolSurface` 按角色挑规则），内核只按交上来的名单吸附并剔除未注册的名字。核心来源直接进声明面；MCP 这类可选来源先通过 `source_list / source_get` 发现，`source_set_enabled` 之后在下一个 Step 进入声明面，超出 schema 预算的整组推迟。这样工具目录可以很大，实际 schema 仍然可控。

组装同时完成 token 估算和压缩判断。完整输入超过 hard 线时，ContextManager 压缩 Message 条目并重新组装环境项。最终产物写入 `StepInput`：

```rust
struct StepInput {
    model: String,
    api: Option<Arc<dyn ModelApi>>,
    context: ModelContext,
}
```

Provider 在请求边界把 `ModelContext` 投影成协议需要的 system、messages 和 tools。工具未注册时，Loop 仍可完成上下文组装，并在生成入口返回明确的模型路由错误。

### 3.2 请求模型并收集输出

`generate_model_output` 发起流式请求。文本和思考增量立即作为 `AgentEvent` 推送给客户端，同时累积到本次响应；工具调用按 `tool_use_id` 分槽，参数片段跨多个 delta 拼接。

模型流结束后形成 `ModelOutput`：

```rust
struct ModelOutput {
    text_response: String,
    thinking: String,
    thinking_signature: Option<String>,
    tool_calls: Vec<PendingToolCall>,
    usage: Option<Usage>,
}
```

`PendingToolCall` 是流式工具调用的半成品：

```rust
struct PendingToolCall {
    id: String,
    name: String,
    args_json: String,
}
```

`args_json` 保持 JSON 字符串，因为模型也是逐字生成参数文本。调用结束后再统一解析。并行工具调用的增量可能交错到达，按 id 分槽可以避免参数写进错误的调用。

模型接口返回真实 usage 后，ContextManager 用实际 token 校准本地估算。`Usage` 事件同时携带真实用量和当前上下文快照，供界面显示。用量在模型接口里是内部对象 `Usage`，出线之前由 `loop_runner` 投影成接口对象的 `UsageReport`，事件本身仍是协议层的报文形状。

用量观测还包括 cache read 和 cache creation。ContextManager 在内存中保留最近 64 个样本，`ContextSnapshot` 展示最近 20 条，用于判断上下文组成、工具 schema 和缓存命中随时间的变化。

### 3.3 没有工具调用时

模型给出纯文本回答后，assistant 消息先写入历史。代码里这一步发生在工具判断之前，因为带工具调用的 assistant 消息也要先落盘。

没有工具调用时，Runtime 领取全部 `NextTurn` 输入：

- 队列非空：这些输入按原顺序写入历史，重新生成 `TurnModel`，同一个 Run 继续下一个 Turn。
- 队列为空：执行 `Stop` Hook。Hook 放行后进入 `Completed`，写入 `RunEnded` 并广播 `RunSettled`；Hook 拒绝时把原因作为新输入，继续同一个 Run。

`Stop` Hook 有连续拒绝上限（`MAX_STOP_DENIALS`，当前 3）。超过上限后本次 Run 强制结束，避免检查脚本永久阻止会话收尾。

## 4. 工具批次怎样执行

模型一次可以要求多个工具调用。AgentLoop 把整个批次当成一次 Step 的后半段处理：

```mermaid
flowchart TB
    input["模型给出的 N 个工具调用"]
    parse["解析参数<br/>坏 JSON 直接生成错误结果"]
    permission["PermissionEngine<br/>Allow / Ask / Deny"]
    schedule["按并发声明调度<br/>安全调用并发，独占调用串行"]
    reorder["按原始 tool_use 顺序回正"]
    budget["应用单结果与整批预算<br/>超限正文落盘"]
    persist["合并为一条 ToolResult 消息写入历史"]
    events["逐个广播 ToolCallEnd"]

    input --> parse
    parse --> permission
    permission --> schedule
    schedule --> reorder
    reorder --> budget
    budget --> persist
    persist --> events
```

### 4.1 参数校验先于执行

每个调用的参数先作为 JSON 解析。解析失败的调用不进入工具执行，直接回一条“参数无效（疑似输出被截断）”的错误结果，让模型重新发起该调用。模型输出达到 token 上限时，工具参数经常只剩半截 JSON，执行这种参数比返回错误更危险。

解析成功后先归一参数形状：单数 `path` 并进 `files` 这种容错由工具自己声明（`Tool::normalize_input`），平台只调用它并在结果末尾附上那句说明——内核不认识任何具体工具的参数别名。再跑工具自己的语义校验（`validate_input`），不过就退回并附用法；最后才把路径与命令事实交给权限引擎。

失败调用仍生成对应的 `ToolResult`，保持调用与结果配对完整。

### 4.2 权限与调度

每个可执行调用把工具事实交给 `PermissionEngine`。规则返回 `Deny` 时直接生成拒绝结果；返回 `Ask` 时，Runtime 进入 `WaitingForUser`，通过 `pending_interaction` 等待客户端提交审批。审批完成后再继续执行。

调度看的是路径冲突，不看工具怎么声明：整批放行的调用一起进并行池（上限 8，`MAX_TOOL_CONCURRENCY`），同批内声明了同一个路径的那些按声明顺序串行。理由是会互相改坏的是同一个文件或同一个目录，工具叫什么不重要——同一个文件上的 `read_file` 与 `apply_patch` 也必须排队。要用户点头的调用不进并行池，走审批通道（窗口 120 秒，取消、超时、断线一律按拒绝）。

并发执行返回完成顺序，而模型协议要求工具结果与调用顺序对应。Loop 在写入历史前按原始 `tool_use` 顺序重排结果。

### 4.3 结果整形与持久化

整批工具结果最终写入一条 `ToolResult` 消息，紧跟在包含 `ToolUse` 的 assistant 消息之后。中间插入其他消息会破坏 provider 的配对约束。

结果有三层大小控制：

| 层级 | 限制 | 超限后的结果 |
| --- | --- | --- |
| 单个工具 | 按窗口推导：窗口的 5%，下限 20,000 字符（`spill_limit_chars`） | 完整正文写入会话数据目录，正文保留最多 8,000 字符预览和 `ToolArtifactRef` |
| 单条消息总量 | 单条上限 × 这条消息里的结果条数 | 超出剩余额度的结果落盘；预览大小不超过剩余额度 |
| 模型输入 | 上下文管理器按窗口和调用数量公平分配工具结果预算 | 并行批次中的每个结果都保留一部分正文 |

批级的式子由产出侧（按批宽 8 算）与出口侧（按消息里实际条数算）共用一份，两处的尺子才是同一把：各拿一个数的话，中间那一段结果会既落不了盘、又在出口被切掉，模型既没有全文也没有路径。

落盘目录是 `sessions/<session_id>/tools/`——这是产品的布局，由业务实现的 `ArtifactStore` 定，内核只知道「这条结果太大了」和「存哪由你」。同一结果先因单工具上限落盘，随后又触发整批预算时，只缩短预览，已有 `ToolArtifactRef` 继续指向原始全文。

`read_file` 显式豁免单工具落盘和批级落盘：它本身读取的就是完整文件，再把读取结果落盘会让模型在 artifact 之间循环。其它工具读取该 artifact 时仍走正常规则。是否豁免看结果自己带的标记（读自 artifact 的结果不再落盘），不挂在工具声明上。

历史写入后，每个结果广播 `ToolCallEnd`。工具执行期间的进度通过 `ToolProgress` 发送；这些实时事件供界面展示过程，不进入消息历史。

### 4.4 工具失败与循环保护

`Outcome` 区分三类结果：`Fault`（工具没干成）、`Denied`（被权限或可用集合拦下）、`Done { bad }`（干完了，结果不好）。只有 `Fault` 计入连续失败保护：`Denied` 是用户主动把关，`Done { bad }` 要模型自己根据输出调整策略，两者都不算。

同一 Step 的全部工具调用都是 `Fault` 时，连续失败计数加一；出现任一其它结果时清零。连续失败达到上限（`MAX_CONSECUTIVE_TOOL_FAILURES`，当前 4）后，Loop 先把失败结果写入历史，再结束当前 Run，让模型和用户都能看到失败原因。

## 5. 状态、取消与收尾

### 5.1 三类状态

协议层有两个状态枚举，各自回答不同问题：

| 枚举 | 持有者 | 取值 | 用途 |
| --- | --- | --- | --- |
| `AgentRunState` | `AgentRuntime` | `Idle`、`Running`、`WaitingForUser`、`Settled`、`Cancelled`、`Error` | 控制新输入立即执行还是排队 |
| `Phase` | `AgentLoop` | `Initializing`、`PreparingStep`、`GeneratingModel`、`ExecutingTools`、三个终态 | 向客户端展示当前 Step 的细粒度阶段 |

`Phase` 是执行过程的观测面。代码顺序决定下一步动作，`can_transition` 只负责拦截非法跳转并广播 `PhaseChanged`。

```mermaid
flowchart LR
    init["Initializing"]
    prep["PreparingStep"]
    gen["GeneratingModel"]
    tools["ExecutingTools"]
    done["Completed"]
    cancel["Cancelled"]
    fail["Failed"]

    init --> prep
    init --> cancel
    init --> fail
    prep --> gen
    prep --> done
    prep --> cancel
    prep --> fail
    gen --> tools
    gen --> done
    gen --> cancel
    gen --> fail
    tools --> prep
    tools --> cancel
    tools --> fail
```

### 5.2 取消

每次 Run 启动时，Runtime 从 `scope_cancel` 派生一个新的 `cancel`。`abort` 只取消当前 Run，下一轮重新派生令牌；销毁 Session 则取消父令牌，当前 Run 和后续维护任务都会收到信号。

Loop 在三个位置检查取消：

1. 开始新的 Step 之前。
2. 等待模型流的 `select!` 分支。
3. 等待工具批次的 `select!` 分支。

如果模型流已经产出包含 `ToolUse` 的 assistant 消息，取消路径会为未完成的调用补写“已取消”的 `ToolResult`。下一次组装上下文时，每个工具调用仍然有对应结果。

### 5.3 失败与部分结果

模型请求遇到流中断时，已经收到的正文和思考会写成 assistant 消息；Run 以错误结束，界面保留已有内容。上下文超长时，Loop 先校准用量，执行一次同步压缩并重新组装，然后只重发一次。

工具和 Loop 外层都有 panic 隔离。单个工具 panic 会转成一条执行故障结果，整批继续；Loop panic 会进入统一失败收尾，避免 Runtime 永久停在 `Running`。

每个 Run 的终态都会写入 `RunEnded`。`LoopEnd` 在每轮工具批次结束时发送，供 Hook 和扩展观察循环边界；`RunSettled` 只在整个 Run 真正结束时发送一次，成功、取消、失败都一样（终态在 `outcome` 里，失败前的 `Error` 只交代原因），客户端据此恢复输入态。

## 6. 长任务、子 Agent 与 fork

有些工作会超过当前 Step，例如一次长时间运行的 shell 命令，或交给独立 Agent 的代码调查。`ExecutionResources` 里装三样：文件读取追踪、后台作业钩子（`BackgroundWork`：本 agent 名下还有没有没完的活、收尾前要不要等）和产品的能力包。作业本身的登记、终态、通知、输出预算在 core 的 `BackgroundRegistry`，起进程的手艺在业务的 `ProcessExecutor`。

```mermaid
flowchart TB
    loop_["主 AgentLoop"]
    shell["shell_exec"]
    spawn["spawn_agent"]
    tasks["BackgroundRegistry<br/>作业登记与终态（core）"]
    background["ProcessExecutor<br/>起进程（业务）"]
    sub["子 AgentEntry + AgentRuntime"]
    notify["Session 任务通知"]
    main["主 AgentRuntime"]

    loop_ --> shell
    shell --> background
    background --> tasks
    loop_ --> spawn
    spawn --> sub
    sub -.->|"状态按需投影"| tasks
    background --> notify
    sub --> notify
    notify --> main
```

`shell_exec` 交给 `ProcessExecutor` 起进程：前台等到窗口内退出就返回完整结果，等不到就把同一个任务转后台并登记进 `BackgroundRegistry`。输出写进会话数据目录，登记行记创建它的 agent。作业落定时框架产出通知事实（完成、失败、进度、静默），经业务的 `BackgroundNotify` 折成收件箱条目回到发起它的 Agent；Runtime 通过统一 `deliver` 入口接收，需要唤醒时启动新 Run。`task_list / task_output / task_terminate` 三个工具经 `ToolContext` 的能力包读同一张登记表，不另立一份任务注册表。

子 Agent 是 Session 的正式成员，拥有独立 agent id、消息历史、事件流和 Runtime。主 Agent 通过 `spawn_agent` 创建成员，通过 `send_to_sub_agent` 派遣，通过 `stop_sub_agent` 打断它正在跑的那一轮；子 Agent 的报告作为一条待投递消息回到主 Agent。界面上的执行单元条把子 Agent 与后台命令显示在一起，那是成员表与作业表两份投影的并置，不是同一个注册表。

`fork_current` 用于长任务阻塞当前对话的场景。主 Agent 把正在执行的工作转成后台子 Agent，前台主 Agent 回到空闲并继续接收用户输入。队列按投递时机分家：`NextStep` 输入跟随原执行，`NextTurn` 输入留给前台主 Agent。

## 7. 模块和代码落点

| 能力 | 代码符号 | 源文件 |
| --- | --- | --- |
| 执行实体 | `AgentRuntime`、`RuntimeDeps`、`Delivery`、`DeliveryTiming` | `wem-rs/crates/wem-agent-core/src/agent/runtime/agent.rs` |
| Run 循环 | `AgentLoop`、`Turn`、`StepInput`、`ModelOutput` | `wem-rs/crates/wem-agent-core/src/agent/runtime/loop_runner.rs` |
| 模型路由 | `ModelRouter`、`TurnModel`、`RouteFailure` | `wem-rs/crates/wem-agent-core/src/agent/runtime/model_router.rs` |
| 工具批次 | `PendingToolCall`、`tool_batch`、执行门 | `wem-rs/crates/wem-agent-core/src/agent/runtime/{tool_batch.rs,tool_gate/}` |
| 上下文 | `ContextManager`、`ModelContext`、`ContextEntry`、`CompactionStrategy` | `wem-rs/crates/wem-agent-core/src/agent/context/` |
| 后台作业框架 | `BackgroundRegistry`、`BackgroundWork`、`BackgroundNotify` | `wem-rs/crates/wem-agent-core/src/agent/background/` |
| 执行资源 | `ExecutionResources` | `wem-rs/crates/wem-agent-core/src/agent/runtime/resources.rs` |
| 成员与会话 | `Session`、`AgentEntry`、`SessionDeps` | `wem-rs/crates/wem-agent/src/agent/sessions/` |
| 角色与额度 | `AgentKind`、`role_of`、`ContextLimits`（`max_tokens_for`） | `wem-rs/crates/wem-agent/src/agent/{kind.rs,sessions/agent_key.rs,settings.rs}` |
| harness 配置 | `HarnessConfig`、`HarnessConfigTable`、`apply_to`、`COMPACTION_STRATEGIES` | `wem-rs/crates/wem-agent/src/agent/harness.rs`、`wem-rs/crates/wem-protocol/src/settings/config.rs` |
| 消息事实 | `AgentMessageLog`、`LedgerMessage` | `wem-rs/crates/wem-agent/src/agent/sessions/agent_message_log.rs`、`wem-rs/crates/wem-agent-core/src/agent/ledger/` |
| 模型接入 | `ModelApi`（三家协议适配）在 core；`Endpoint`、`Catalog`、`ModelSelection` 在业务 | `wem-rs/crates/wem-agent-core/src/model_api/`、`wem-rs/crates/wem-agent/src/agent/endpoints/` |
| 后台命令 | `ProcessExecutor`、`ToolCapabilities` | `wem-rs/crates/wem-agent/src/agent/process/executor.rs`、`wem-rs/crates/wem-agent/src/agent/tools/capabilities.rs` |
| 状态与事件 | `AgentRunState`、`Phase`、`AgentEvent` | `wem-rs/crates/wem-protocol/src/wire/agent/event.rs` |

模块职责按执行边界划分：`loop_runner` 编排一次 Run，`tool_batch` 与 `tool_gate` 处理工具批次，`context` 负责模型输入，`model_api` 负责模型协议，`background` 是作业框架，`sessions` 负责成员和会话生命周期，业务的 `process` 负责起进程、`tasks` 负责作业的落库。AgentLoop 只依赖 `RuntimeDeps` 和当前 Agent 的执行状态，Session 继续管理成员、租约和对外控制面。

## 8. 架构不变量（硬约定）

下面几条在任何情况下都成立。写在这里是为了让后来的人知道哪些东西是故意不在代码里出现的：看到「少了一层」的地方，先回来看这一节，不要顺手补上。

- **一次 Run 恰有一个收口信号。** `RunSettled` 在成功、取消、失败三条路径上都发，且只发一次，终态由 `outcome` 携带；失败前的 `Error` 只交代原因。客户端因此只有一个地方需要等待，不必自己判断刚才的 `Error` 算不算这一轮结束，也不必等事件流关闭才知道跑完了。
- **一个作用域只有一份权限引擎。** 内核只有一条「留空就当场造一份」的口子（`AgentRuntime::new` 的 `permission: None`），语义是「装配方没有既有引擎可共享」——同一个会话里只该用一次（主 agent 出生那一下）；其余出生路径（子 agent 的 `new` 与 `from_checkpoint`）必须把那一份交进来，`from_checkpoint` 的 `permission` 是必传参数正因为如此。审批沉淀的 AllowAlways 与 DenyAlways 是会话级事实；一旦有一份引擎是从头造的，一侧做出的决定另一侧就看不见。
