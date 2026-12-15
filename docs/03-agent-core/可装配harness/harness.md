# 可装配 harness：引擎、业务与 harness 配置

先把三样东西分清楚，再说它们之间的缝画在哪。

## 一台机器，三样东西

把 agent 想成一台机器：

- **引擎**：会跑一轮的那部分。读一句话、决定怎么做、调工具、把结果记下来。它像汽车发动机，只管转，不管装在哪辆车上。
- **业务**：知道「这是谁的对话、能做哪些事、记在哪里」的那部分。它像车身，决定这台机器装在什么车上、给谁开。
- **harness 配置**：一套具名的装配预设——模型、工具白名单、提示词、压缩策略、预算。换一套，同一台机器开起来不一样。

两个词容易混，先分清：**`RuntimeDeps` 是装配结果**（缝的实现加上逐 agent 的参数，构造 `AgentRuntime` 时一次性交进来）；**harness 配置是它的命名预设**（一小段数据，写着这次的模型、工具、提示词、压缩策略、预算各是什么，装配时被翻成 `RuntimeDeps` 里那几个参数）。

「可装配 harness」说的是这件事：发动机不动，用接口和参数把它装成不同的机器。目标不是让用户改内核，而是换一种用法时不改内核。

## core 的边界

一句话：**core 与业务无关、与 agent 具体如何配置无关。**

判断一样东西该不该在 core，只问一句：它知不知道业务、知不知道 agent 怎么配置？知道就不该在。

按这条，下面这些都不在 core：

- 谁是主 agent、谁是谁派的。一个会话一个主 agent、子 agent 归谁派，是业务的规矩——core 的运行时类型里没有「主/子」这个词（没有 `AgentKind`、没有 `parent`），业务按自己的 `role_of(agent_id)` 定角色
- 会话与作用域。core 只收一个不透明的关联键，不解释、不查询、不判断归属
- 服务商目录与模型路由表。哪几家服务商、哪把 key、默认模型是谁、`/model` 改的是哪一份——都是产品配置，住在业务；core 只按身份问「这个 agent 这一轮用哪个模型」
- agent 怎么配。模型、采样、工作目录、预算、工具白名单、身份覆盖打包成业务侧的配置，core 只拿到拆开后的那几个参数
- 产物与快照存哪。目录布局是业务的配置，core 只说「这个结果太大了，你存哪」
- 用不用 git、说明书叫什么名字、哪些路径算危险。环境探针与那份名单是业务的约定，core 只拿探针采回来的事实
- 文案。模型看得见的每一句话都在业务侧，core 只有接口

留在 core 的是机制：循环骨架、事件序号、计量、装配骨架、压缩、权限门、工具平台，以及那些「框架必须问业务」的接口。

四条硬边界，每条一句理由：

1. 不碰盘。产物、快照、指纹、消息事实都走注入的存储接口与回调，core 不知道目录布局
2. 不起进程。起进程是业务的手艺，core 只在 hook 里起进程，那是明确的框架钩子，唯一例外
3. 不认识会话。core 只收一个不透明的关联键，不解释、不查询、不判断归属
4. 没有文案。模型可见的字符串全在业务侧，core 只有接口

### 这一轮清出去的五处

**模型这一路只剩一个两方法接口。** 从前 core 带着端点目录和模型路由表，于是它知道有几家服务商、哪把 key、加了多少采样参数——这些都是产品配置。现在 core 只剩 `ModelRouter`：`resolve(agent_id)` 回一个 `TurnModel`（模型名、provider、窗口），`fallback(agent_id)` 回容灾备选。路由表、端点目录、`AgentConfig` 都在 wem-agent，core 里一个都不剩。`fallback` 特意不给默认实现：给了默认值，新写的 router 会静默失去容灾，明确写一次 None 才说明「这一家确实没有备选」。

**provider 是防腐层，端点目录不是。** 三家的 wire 协议各有各的形状（消息怎么摆、思考怎么带、用量怎么报），`Provider` 把它们收敛成一套内部形状，循环与上下文只认这一套。这层适配是「不认识任何一家产品」的通用能力，留在 core：多接一家协议是内核的事。而「用哪一家、用哪把 key、默认模型是谁」是产品配置，留在业务，装配时选好并把 provider 交进来。两者的界线是：它认识协议，还是认识我们的产品。

**产品事实一律注入。** core 里曾经硬写着 `.wem/AGENTS.md`、`AGENTS.md`、`CLAUDE.md` 这些名字，写着 `.wem`、`wem.json` 是危险路径，写着每一句给模型看的话。现在：说明书文件名由 `EnvironmentProbe::doc_names` 给（沿目录链逐级找、按顺序取第一个命中、合并且封顶是 core 的机制，叫什么名字是产品的约定）；危险路径由 `sensitive_files` 交进来（判定的机制在 core，名单在业务）；文案全在 `PromptText`（核心只决定「什么时候说什么」）。危险命令识别器里那张敏感词表还留着一个 `wem.json`，是已知的尾巴。

**全局配置只剩一个读口。** `RuntimeGlobals` 只回答一件事：`hooks()`。它说的事不多，理由不少——配置热重载时，业务把整个 `RuntimeConfig` 快照一次换掉，内核每次读到的都是同一版本内的自洽组合。上下文额度不再走这个读口：它现在就是一个数（`RuntimeDeps.context_max_tokens`），装配时算好交进来，内核不认识「主一份、子一份」这种配置形状。内核认识的东西越少，这份自洽越容易保证。

**主与子不在内核里。** `AgentKind`、`parent`、两套上下文额度（`ContextLimits`）都搬回业务了：分别住在 `agent/kind.rs`、会话的成员表、`agent/settings.rs`。内核拿到的是三个具体的东西——`RuntimeDeps.agent_id`（None = 业务说的那个主 agent；带 id 的那些收尾前要把报告交回去）、`RuntimeDeps.context_max_tokens`（业务按角色挑出该用的那个上限，内核只拿它与模型窗口取小）、业务 `ToolSurface` 交上来的一份名单（`names(allowed, registry)`，不再收角色）。`MessageKind::SubAgent` 与 `InboundSource::SubAgent` 留着：那是与协议同名的分类值（消息属于哪一类、谁发的），不是角色判断。

## 缝画在哪

引擎只需要外面回答几个问题：模型怎么调、用哪个模型、内部消息怎么翻成模型能看懂的、工具怎么执行、这一步给哪些工具、事件发给谁、上下文要不要压怎么压、文案怎么写、产物与快照存哪、环境事实从哪采、后台作业怎么起、全局配置长什么样。

每个问题定义成一个接口，**引擎在下、业务在上**：接口写在引擎这边，业务实现后交进来，有些接口 core 也自带一份默认实现。引擎从此不认识「会话」，只认识这些「谁」。

### 模型

- `Provider`：循环要调模型时问一次。交过去 system、messages、tools，还回一串流。三家协议差异全在实现里
- `ModelRouter`：每个 Turn 开头问一次。用哪个模型、配哪个 provider、窗口多大；重试耗尽后切哪个备选

### 循环的四件事

- `EventSink`：每产生一个事实就 `emit` 一次。实现必须把自己的事办完再返回——账本就在这一步落盘，返回得早了断电会少一条。谁在听、听了做什么，循环不知道
- `ToolRunner`：拿到一批工具调用时问一次，还回一批结果。权限判定、审批、并发调度、审计、超限落盘全在实现里；循环拿不到工具本体，也拿不到放行凭据
- `ContextProject`：每次调模型前，把内部条目翻成 system 与 messages。业务自定义的角色（子 agent 汇报、环境注入）在这里决定翻译成什么或丢掉
- `ContextTransform`：压缩在循环面前的唯一出口，三个时机各问一次——用量校准后要不要排一次压缩、装配出口有没有压不动的警告、模型报超窗后怎么就地恢复。压缩用哪个 provider 由业务选好传进来（`schedule` 同时收本轮 provider 与压缩 provider，后者空就是沿用本轮）

### 上下文与配置

- `PromptText`：框架要说任何一句模型看得见的话之前问一次。不给默认实现——一给默认值，那段话就变成事实上的产品文案，又漏回内核。子 agent 的身份段不在这份接口里：那是业务自己拼的（`DefaultPrompt::sub_agent_identity`），作为 `system_prompt_override` 交进来；内核在 override 之后照旧补 `override_rules` 与安全段——换角色不换行为底线
- `CompactionStrategy`：每次组装判断要不要压、压哪一段（`Keep` / `Mask` / `Summarize`）。只要偏好，可行性由 core 判，见 `04-context-management/03-compaction-strategy.md`
- `ToolSurface`：每步问一次「这个 agent 这一步拿哪些工具」。`names(allowed, registry)` 不收角色——角色是业务的事实，名单是它算出来的结论；未知工具名时，`explain_unknown` 决定怎么跟模型说。内核不认识任何工具名
- `RuntimeGlobals`：全局生效的那份配置，一个读口（钩子集合）
- `BackgroundWork` / `BackgroundNotify`：后台作业的两头。循环收尾前问「本 agent 名下还有没有没完的活」；作业落定后框架产出通知事实，投给谁、唤不唤醒由实现定

### 存哪与环境

- `ArtifactStore` / `EditSnapshotStore` / `HistoryQuerySource`：产物存哪、编辑快照存哪、历史从哪查。目录布局、文件名、怎么写，全在实现里
- `EnvironmentProbe`：装配环境块与文件夹说明书时问一次——仓库根、文件夹名、git 状态，以及说明书文件名清单（`doc_names`）。跑 git 是业务的手艺，内核不认识 git

### 循环不认识的两样

- **权限**。工具执行的实现里过权限引擎，拿到放行凭据才构造工具上下文。循环既不认识引擎也不认识凭据
- **账本**。事件出口的实现里监听「消息结束」，由业务落盘。内核不写盘

另有一类缝不在这份清单上：业务内部的回调。七个会话工具（`spawn_agent`、`send_to_sub_agent` 那套）要动会话状态，工具域却没资格认识会话，于是业务自己又留了一道 `AgentControl`：工具域只认这个面，`SessionControl` 实现它。形状和 core 那些接口一样——用它的人定义，有能力的人实现。

## RuntimeDeps：缝装上之后的实物

接口是纸上的，`RuntimeDeps` 是装好的那一份。它是构造 `AgentRuntime` 时一次性传进来的依赖包：一半是缝，一半是逐 agent 的参数。

```rust
pub struct RuntimeDeps {
    // 身份与额度：业务算好的结果
    pub agent_id: Option<String>,          // None = 业务说的那个主 agent；带 id 的收尾前要交回报告
    pub context_max_tokens: Option<u32>,   // 业务按角色挑好的那个上限；内核只跟模型窗口取小

    // 缝：由业务实现后交进来（core 有几样带默认实现）
    pub router: Arc<dyn ModelRouter>,
    pub globals: Arc<dyn RuntimeGlobals>,
    pub prompt: Arc<dyn PromptText>,
    pub surface: Arc<dyn ToolSurface>,
    pub compaction: Arc<dyn CompactionStrategy>,
    pub transform: Arc<dyn ContextTransform>,
    pub projector: Arc<dyn ContextProject>,
    pub sink: Arc<dyn EventSink>,
    pub probe: Arc<dyn EnvironmentProbe>,
    pub artifact_store: Arc<dyn ArtifactStore>,
    pub edit_snapshots: Arc<dyn EditSnapshotStore>,
    pub history: Arc<dyn HistoryQuerySource>,
    pub persist_fn: PersistFn,
    pub input_persist_fn: InputPersistFn,

    // 逐 agent 的参数
    pub working_dir: PathBuf,
    pub budget_tokens: Option<u64>,
    pub allowed_tools: Vec<String>,
    pub system_prompt_override: Option<String>,
    pub compact_provider: Option<Arc<dyn Provider>>,
    pub sensitive_files: Vec<String>,

    // 运行期共享的
    pub tools: Arc<ToolRegistry>,
    pub execution: Arc<ExecutionResources>,
    pub stats: Arc<AgentStats>,
}
```

为什么打个包而不是十个参数：依赖多且生命周期跟 runtime 一样长，逐个传会把每个签名写成流水账；打包之后「一个 agent 从哪来、带什么」只有一处可读。

装配点只有一处：wem-agent 的 `session_deps::runtime_deps()`。**主 agent 与子 agent 不是两条构造路径、也不是两个类型**——同一份构造跑两遍，差异由业务在那一刻算好：`role_of(agent_id)` 定角色，角色决定上下文额度取 `main_max_tokens` 还是 `sub_agent_max_tokens`（`max_tokens_for`，落地成了 `context_max_tokens` 那一个数）、拿哪一份工具面（`SessionToolSurface::new(enabled_sources, kind)`）、要不要带上 `agent_id`；再叠上事件出口（会话的还是自己的）、`persist_fn` 与那份 agent 配置。内核收到的是这些结果，不是一个「角色」。

今天哪些用 core 的默认实现，也有讲究：投影用 `ContextProjector`，压缩出口用 `ContextCompactor`，压缩策略用 `ThresholdStrategy`——这三样是机制的自然形态，业务直接用。业务自己实现的是文案（`DefaultPrompt`）、工具面（`SessionToolSurface`）、路由（`RegisteredRouter`）、全局配置（`SessionGlobals`）、探针（`GitProbe`）与存储那几样。

## 为什么要分

分了之后能做三件现在做不了的事：

1. **同一台引擎跑不同角色**。主 agent 全量工具，审阅 agent 只读，子 agent 窄集——换一组参数与实现就行，不改代码。今天主/子就是同一份 `RuntimeDeps` 装两遍：同一个 `AgentRuntime` 类型，差别全在业务交进去的参数里（最直白的一处：`agent_id` 有没有值，决定它收尾前要不要交回报告）
2. **第二种用法出现时不用重写**。这一件还没到：无界面运行（`wem run -p`）今天走的是同一个 daemon 会话，不是另一套实现；真要有第二种跑法再给它一组更瘦的实现，接口这头已经备好
3. **能做实验**。两组参数跑同一批任务，比成功率与成本；结果能存、能复现

不分的话，这三件都得改内核。

## 三条铁律

- **依赖只往下**。引擎不认识业务，业务认识引擎。反过来一行都不行（`wem-agent` 的 `tests/dependencies.rs` 钉着）
- **形状只有一份**。引擎与业务之间传的东西，定义只在接口里，两边都从它取
- **能配的配，不能拼的不拼**。参数（压缩阈值、并发数、工具白名单）放出去让人调；循环顺序、账本怎么写、权限怎么判，拼了就坏，不给配

## 次序

不要一次做完。先抽最薄的（事件出口，纯搬家），再抽模型调用，再抽工具执行（这一刀最值钱，引擎从此拿不到工具本体），最后抽上下文。每一步行为零变化，测试一条不改全过。

## 骨架：不能组装

- 循环顺序。顺序错一步，账本与视图就不同源
- 账本写入。追加事实、压缩边界换算、崩溃恢复，这是数据不丢的保证
- 事件序号与续传。epoch 加 seq 是断线不丢事件的基础
- 权限门。放行必须拿到 Clearance，配置不能绕开类型
- 工具调用与结果配对。乱序或孤儿结果会让 provider 报 400

五条都有测试钉着，属于架构不变量，不进配置文件。

## 策略：可以组装

- 上下文装配顺序。`pipeline` 写死，可以配成哪些段要、什么顺序
- 压缩判据。已经是 trait（`CompactionStrategy`），见下节——这是目前唯一一个真被抽成策略的
- 工具执行前后处理。三类固定 hook，可挂任意处理器
- 工具集与白名单。已可配：`allowed_tools` + `ToolSurface` 定名单，harness 配置可以按名字整体换一份（`spawn_agent(harness:)`，见下节）
- 子 agent 派发策略。可配并发数、隔离方式、模型
- 失败处理。可配重试次数、退避、要不要切备选
- 模型路由。可配主模型、备选、温度、思考档位
- 循环边界动作。LoopEnd 只发事件，可挂处理器

八项里只有三项现在值得做成可配：压缩判据（已做）、hook 命令、子 agent 并发。其余等真出现第二种形状。

### 已经做的那一个：压缩策略

为什么抽它：coding agent 的上下文大头是工具输出，几百字的命令结果可以机械折叠掉；决策 agent 的上下文是长对话、结论与偏好，每一句都带信息，该整段留着靠摘要去缩。两套判据没法用一组阈值同时表达，所以「要不要压、压哪一段」交给装配时选的 `CompactionStrategy`，而折叠怎么执行、账本边界、硬上限兜底留在 core。细节在 `04-context-management/03-compaction-strategy.md`。

它也是后面所有策略的样板：**策略只表达偏好，可行性由机制判**。策略说「宁可机械折」，折完够不够小由 core 实测，不够就升级成摘要；策略说「这一步不压」，但窗口已经装不下，core 照样压。偏好可以交出去，装不装得下这件事必须有人管。

## 参数可调不等于策略可换

把数字搬进配置，用户能调能实验，但策略形状还是我们定的那一个。前者现在就能做：压缩阈值、热区下限、并发数、hook 命令。后者是真的换一套判据（压缩策略那样），要等真出现第二种形状才抽 trait。

## 外观：可组装但不在 harness 里

消息渲染、命令、快捷键、主题都在客户端。pi 的扩展大半在这一层，因为它是单进程；我们内核与客户端隔着协议。

## 代价

- 组合爆炸。三个挂点各三种策略就是二十七种，只能测单个策略正确加挂点契约
- 配置错误变成运行时错误
- 诱导过度设计，harness 变成配置解释器

只有一种用法、策略没真实差异、没人做实验时，它是纯负担。

## 意义

组装 harness 是让别人不改内核就能改行为。四种情况有意义：一个内核跑多种角色、不同用户不同默认、做实验、第三方发配置。

## harness 配置：把装配方法存成一套具名预设

装配方法要能保存、复用、持续维护，载体是一份**具名的 harness 配置**。

为什么这么叫：它答的是「这次用哪一整套装配」——模型、工具白名单、提示词、压缩策略、预算写在同一个名字底下，可以切换、可以版本化、可以分享。名字里带 harness 是为了说明预设的是那一整套装配，不是装东西的容器（那是包），也不是可执行插件。

### 今天做到哪一步

**形状有了。** `wem.json` 的 `agent.harness` 段，配置名到一套配置，字段全可缺省：

- `model`：用哪个模型（必须是已注册的）
- `tools`：这套配置能用哪些工具（必须是主 agent 可用范围的子集，且子 agent 拿得到）
- `prompt`：角色说明，接在子 agent 身份段之后进 system
- `budget_tokens`：单次 Run 的 token 预算（不能超过主 agent 的）
- `compact_threshold`：压缩线
- `compaction`：压缩策略的名字（今天只有 `threshold`）
- `hot_window_floor_tokens`、`max_tool_concurrency`、`sub_agent_concurrency`：形状与校验在，旋钮还没有（内核那边是常量）

缺省即沿用主 agent 那份；一个字段都不写就是今天的行为。

**校验有了。** daemon 的 `validate_harness_configs` 在启动、写盘、热重载三条路径上都跑：压缩线 0.5–0.95、两个并发 1–32、热区下限 1000–100000（0 会让热区归零、压缩退化成每步都压，所以 0 必拒）、工具名必须在注册表里（别名也算）、压缩策略名必须是认识的那几个、预算写 0 与空的 prompt 都必拒（「没有」不写成 0 或空，删掉字段才是「不加」）、配置名不能为空、重名在解析时就报错。报错点名「哪个配置、哪个字段、允许范围」。坏配置不允许带着跑起来。

**按配置装配接上了（子 agent 这一条路）。** 一次 `spawn_agent(harness: "reviewer")` 走四步：

1. **按名字读配置**：在 `RuntimeConfig.harness` 快照里查（随整份配置热重载一起换）。名字不存在就把可用的那几份列出来——不静默退回默认
2. **装到子 agent 的配置上**：`harness::apply_to`，纯函数，先把所有检查判完再落：模型、工具名单、预算、压缩线、压缩策略。配置里没写的沿用主 agent 那份
3. **收窄检查**：越权当场拒，不静默夹掉——工具必须落在主 agent 这台会话此刻的可用范围里；工具还必须落在子 agent 拿得到的那一集里（写了也永不进声明面，等于没生效）；预算不能超过主 agent 的。名字也在这一步核对：模型得在已注册模型表里、压缩策略得是认识的那几个
4. **落进 agent 自己的配置**，装配时再翻成 `RuntimeDeps`：压缩策略的名字落在 `AgentConfig.compaction_strategy`（跟着行持久化，休眠唤醒不会悄悄换一份），`runtime_deps` 按名取实现，没写就是 core 的默认阈值策略

角色说明（`prompt`）由业务接在子 agent 身份段之后进 system——身份段不丢，子 agent 得知道结果要交回谁。权限不必检查：子 agent 与主 agent 共用同一份权限引擎，这里就没有放宽它的旋钮。

**还没做的**：把配置接给会话的主 agent（今天只有子 agent 按名字读它）。

### 设计

一套 harness 配置里装四类东西：

- 压缩参数。阈值、热区比例、用不用机械折叠、摘要预算，以及压缩策略是哪一份
- 执行参数。工具并发上限、单条与批预算比例、重试与退避
- 派发参数。子 agent 并发数、工具白名单、模型路由
- 挂载命令。hook 事件到命令的映射，以及 system prompt 片段

不装骨架。循环顺序、账本写入、权限门、事件序号不进配置，装进去就允许用户造出坏 agent。

三级作用域，加载顺序固定为内置默认、用户级、项目级、会话级，后者覆盖前者：

- 项目级 `.wem/harness.toml`，跟代码一起进 git
- 用户级 `~/.wem/harness/*.toml`，个人的习惯，跨项目复用
- 会话级，运行时覆盖，子 agent 可以用另一套配置

启动时校验。写错键名立刻报，不留到运行时。配置只在会话开始时生效，中途不换——中途换会把 prompt cache 的前缀打断。

复用靠名字和版本：能 diff、能 A/B（两套配置跑同一任务集）、能发布。这是做实验缺的那块基础设施，没有它，实验结果没法沉淀。

三条要守住：

- 配置是数据不是代码。只有参数与命令引用，不含可执行逻辑，否则就变成插件系统，跨语言、沙箱、ABI 全来了
- 先做文件不做商店。等有人真想分享再谈分发
- 默认配置必须永远存在。所有字段可缺省，缺省等于现在的行为，否则会出现「没有配置就跑不起来」

还有三件想清楚了但没做：`/status` 显示当前会话用的是哪套配置、`wem harness show` 列出所有配置、`wem --harness reviewer` 只对这次启动生效。

## 与 pi-agent-core 的对照

参照 pi-agent-core：引擎四个文件，状态只有 messages 与 tools 两个数组，零持久化、零权限、零会话概念。

它靠三招做到不认识业务：

- 接口全定义在引擎侧，业务实现后构造时交进来，引擎不 import 任何业务包
- 事件出口是一个回调，引擎不知道谁在听、听到做什么
- 业务自定义消息原样存、原样发，只在转成模型输入那一步由业务翻译

这三招我们照做了：接口在引擎侧、事件出口是回调、业务自定义的角色只在投影那一步翻译；权限挂在工具执行里，账本挂在事件出口的监听者上，引擎都不认识。

不抄的两条：

- 上帝类。四千多行把持久化、压缩、重试、扩展、工具注册塞在一处，靠六个 install 方法叠加，读不出顺序依赖。我们拆成模块挂到会话上
- 事件无序号。它靠对象引用把消息和会话条目对回去，`indexOf` 兜底。我们的 epoch 加 seq 更强，别退回去

## 示意图

缝的位置：循环只认 `RuntimeDeps` 里那几个接口，实现要么在业务，要么是 core 自带的默认。

```mermaid
graph TB
    subgraph core["内核 wem-agent-core"]
        L["AgentLoop<br/>一轮的执行体"]
        D["RuntimeDeps<br/>缝 + 参数"]
        T["ToolGate<br/>ToolRunner 的实现"]
        DEF["ContextProjector / ContextCompactor / ThresholdStrategy<br/>三份默认实现"]
    end
    subgraph biz["业务 wem-agent"]
        SD["session_deps::runtime_deps<br/>唯一的装配点"]
        RO["role_of(agent_id)<br/>按角色挑额度与工具面"]
        R["RegisteredRouter<br/>ModelRouter"]
        G["SessionGlobals<br/>RuntimeGlobals"]
        PT["DefaultPrompt<br/>PromptText"]
        SU["SessionToolSurface<br/>ToolSurface"]
        PB["GitProbe<br/>EnvironmentProbe"]
        EV["AgentEventStream<br/>EventSink"]
        ST["ArtifactStore / EditSnapshotStore / HistoryQuerySource"]
    end
    RO --> SD
    SD --> D
    D --> L
    D --> DEF
    L --> T
    R -.实现.-> D
    G -.实现.-> D
    PT -.实现.-> D
    SU -.实现.-> D
    PB -.实现.-> D
    EV -.实现.-> D
    ST -.实现.-> D
```

一眼看清三件事：`RuntimeDeps` 是唯一的口子（循环没有第二个拿东西的地方）；业务不需要实现每一个接口，机制那几样直接用 core 的默认，只在「这是我们产品的说法」的地方自己写；角色（主还是子）不进内核——它在装配前一步就变成了 `agent_id` 与 `context_max_tokens` 两个值。

权限与账本挂在哪：

```mermaid
graph LR
    L["AgentLoop"] -->|"一批调用"| TG["ToolGate"]
    TG -->|"判定"| PE["PermissionEngine<br/>在 core，但循环不认识"]
    PE -->|"Clearance 放行凭据"| TG
    TG -->|"构造 ToolContext 才能调"| TB["工具本体"]
    L -->|"每产生一个事实"| ES["EventSink 的实现"]
    ES -->|"消息结束事件"| LOG["消息日志<br/>业务落盘"]
```

harness 配置怎么进装配：校验 → 进快照 → spawn 按名读 → 装成 `RuntimeDeps`。

```mermaid
graph TD
    F["wem.json 的 agent.harness 段"] --> V["validate_harness_configs<br/>启动 / 写盘 / 热重载同一份"]
    V -->|"越界、未知名当场拒"| X["启动失败 / 重载被拒"]
    V -->|"随整份配置换快照"| H["RuntimeConfig.harness"]
    H -->|"spawn_agent 的 harness 参数按名读"| A["子 agent 的配置：模型 / 工具 / 预算 / 压缩策略<br/>越权当场拒"]
    A --> SD["session_deps::runtime_deps"]
    CFG["其余配置 + 业务实现"] --> SD
    SD --> D["RuntimeDeps 整体交给 AgentRuntime"]
```

第二个消费方还不存在：无界面运行今天走同一个 daemon 会话，同一份装配。
