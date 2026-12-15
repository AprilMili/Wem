# 上下文管理器

每个模型调用前，AgentRuntime 都要回答同一个问题：这一步发给模型什么。

消息历史里是发生过的事实，不能原样当请求。rewind 和压缩之后，有些事实已经不再有效；环境是当前状态，恢复进程时拿不到旧值；工具声明必须和本轮执行使用同一份；请求还不能超过模型预算。ContextManager 的工作就是把这些输入整理成一份合法、可预算、可重放的模型请求。

这里的 Step 指一次模型调用的准备与发送。模型返回工具调用后，工具执行会写入新的消息，下一次模型调用就是下一个 Step。

## 上下文额度

模型声明的上下文窗口是硬上限，Wem 还可以在这个上限内分别为主 Agent 和子 Agent 设置更小的可用额度。配置写在 `wem.json`：

```json
{
  "agent": {
    "context_limits": {
      "main_max_tokens": 200000,
      "sub_agent_max_tokens": 100000
    }
  }
}
```

两个字段都可以省略；省略或写 `0` 表示跟随当前模型窗口。

这两项是**业务**的事实：`ContextLimits` 住在 wem-agent 的 `agent/settings.rs`，装配时业务按角色挑出该用的那一个（`role_of(agent_id)` → `max_tokens_for`），交给内核的只有一个数——`RuntimeDeps.context_max_tokens`。内核不认识「主」「子」，只把它与当前 Turn 的模型窗口取小：

```text
有效额度 = min(模型窗口, 业务给的那个上限)
```

模型切换后，下一个 Turn 重新取小；有效额度变化会作废旧代际中等待应用的压缩结果。

两个数的性质不同：模型窗口每个 Turn 现算（换模型就在下一个 Turn 反映）；业务给的上限在装配时就定下了——改了 `wem.json` 的 `context_limits` 并热重载后，对新装配的 agent 生效，已经在内存里的 agent 沿用装配时那一个数。

## 分层

上下文域分四块：两份消息数据（含由视图派生的 `ContextUnit`）、一条组装链路、一个 Step 输入、一份观测快照。

| 名字 | 职责 |
|---|---|
| `AgentMessageLog` | 持久 Message 列表，记录对话、压缩、清空、回退和运行结束；`MessageIndex` 是从列表派生的分类索引 |
| `MessageView` | 一个 Agent 的有效消息列表，保存恢复、追加和折叠后的消息 |
| `ContextUnit` | 从 MessageView 派生的原子工作单元，供压缩选择边界 |
| `pipeline` | Step 前的有状态准备：应用压缩结果、处理预算、采集环境、加载说明书、解析工具 |
| `composer` | 纯组装：按结果公平限额、工具配对校验、清理空消息、按顺序生成 `ContextEntry` 并估算 |
| `ModelContext` | 一个 Step 的完整冻结输入：system 字段、工具声明字段，加一组有序条目 |
| `ContextView` | 下一次 Step 的只读预览（内核读模型），出线的 `ContextSnapshot` 由 daemon 投影 |

`ContextManager` 是这套结构的唯一入口。AgentRuntime 持有它，有效消息、用量状态和压缩状态都在它里面；外部通过 `assemble`、`append_message`、`calibrate` 发起动作，通过 `preview` 观察下一次 Step。构造它时拿走两样注入的东西：文案出口（`PromptText`）与环境探针（`EnvironmentProbe`）——内核里没有一句硬写的文案，也没有一个硬写的文件夹名。

```mermaid
flowchart LR
    log["AgentMessageLog<br/>append-only 事实"] -- "装载 / 重放" --> view["MessageView<br/>有效消息列表"]
    view --> pipeline["pipeline<br/>有状态与异步准备"]
    env["环境快照<br/>git / 文档 / IDE"] --> pipeline
    doc["文件夹说明书<br/>文件名由探针给"] --> pipeline
    store["ToolRegistry<br/>进程级工具箱"] --> pipeline
    pipeline --> composer["composer<br/>验证 / 估算 / 投影"]
    composer --> context["ModelContext<br/>冻结的 Step 输入"]
    context --> provider["Provider 客户端<br/>system / messages / tools"]
    provider -- "真实 usage" --> manager["ContextManager<br/>计量校准"]
    context -. "只读预览" .-> snapshot["ContextView<br/>界面观察"]
```

## 消息视图与工具声明

`AgentMessageLog` 是持久事实，`MessageView` 是它经过清空、回退和压缩后的有效消息列表，`ModelContext` 才是发给模型的完整上下文。主 Agent 和子 Agent 各有独立的 MessageView 与 ModelContext，互不混写。

MessageView 有三个来源：

1. 恢复时装载：读取 `AgentMessageLog` 的 Message 列表和历史操作，应用操作得到有效视图，然后调用 `set_messages` 整体放入。
2. 执行中追加：用户输入、助手回复、工具结果先写日志，再调用 `append_message` 进入视图。
3. 压缩折叠：消息列表变成「压缩消息 + 边界之后的原始消息」。

清空对话时，消息列表、用量状态和压缩状态一起归零；策略、用户上下文和文件夹说明书保留，因为它们还是这个会话的属性。

MessageView 里的 `Message` 带发送者和消息类别。Provider 角色投影、超长工具结果截断和用量分账都看类别（`MessageKind`）；发送者（`MessageSender`）只记录谁发的，供界面分类显示。环境更新也带发送者，但它只进入本次候选消息，不写入 MessageView，也不落日志：旧环境值对下一步没有价值，恢复时重新采集才是准确值。

工具相关的数据分两类：`ToolDef` 是本次 Step 冻结的工具声明，不属于历史；`ToolUse` 和 `ToolResult` 是 Message 内容块，属于对话历史。

每一步组装都会从当前 ToolRegistry 重新解析出一份 `AgentToolSet`（名单由业务的 `ToolSurface` 给，内核只按名单吸附），本次 Step 的 Provider 声明和工具执行共用这份快照。两份东西按不同口径用：

- Provider 的 `tools` 参数（结构化声明）用**最新**解析结果：运行中新装的工具、MCP 刷新、`source_set_enabled` 启用的来源，下一步立即出现在声明面里，模型马上能调用；
- system 里那段工具指南是纯文本、属于缓存前缀，用**首次组装时冻结**的那一份，保证 system 逐字节不变。

压缩（本来就要重写上下文）或进程重启时，指南换成最新的，两边重新对齐。代价只有一处且不可避免：`tools` 参数变了，prompt cache 会从工具声明处作废一次。能省的只有「别每次都抖」这一点，因此冻结的是文字，不是能力。

解析输入的名单由业务给（角色在业务那边已经算进了名单，见 `ToolSurface`），加上 `allowed_tools`、`enabled_sources` 和 `tool_schema_budget`。核心来源直接进入声明面；`mcp:<server>` 这类可选来源先通过 `source_list / source_get` 发现，再由 `source_set_enabled` 启用。已启用的可选来源如果会突破 schema 预算，会标记为 deferred：目录仍能看到它，本 Step 声明面不展开它的 operation。

快照里还带一份「结果是否只由输入决定」的问答（`AgentToolSet::repeat_safe`，由工具自己声明）。组装时同一调用重复出现且结果逐字相同的只读结果，后几份会被折成一行占位——这是纯节省，不改变对话事实。

## 一个 Step 怎么组装

AgentRuntime 创建时按业务给的上限（`RuntimeDeps.context_max_tokens`）与模型窗口取小设好有效上下文额度（`effective_context_budget`），装载恢复后的 MessageView 时立即估算消息用量；每个 Turn 开始前再按该 Turn 解析出的模型窗口与同一个上限重算一次。模型没有声明 `ctx` 时先用默认 200k，再与那个上限取小。

```mermaid
sequenceDiagram
    participant R as AgentRuntime
    participant C as ContextManager
    participant P as pipeline
    participant M as composer
    participant V as Provider

    R->>C: assemble(request)
    C->>P: 进入 Step 准备
    P->>P: 应用就绪的后台压缩
    P->>P: 采集环境 / 加载说明书 / 解析工具
    loop 策略说还该压，且压缩仍有进展
        P->>M: system + 环境 + 候选消息 + 工具集
        M->>M: 折叠重复结果 / 出口截断与配对 / 组装
        M-->>P: ModelContext
        P->>P: 同步压缩消息
    end
    P-->>C: 冻结的 ModelContext
    C-->>R: 返回冻结输入
    R->>V: system / messages / tools
    V-->>C: 返回真实 usage 校准
```

具体顺序如下。

1. 对照当前模型与上下文策略。模型名或策略变化会推进压缩代际并作废在途结果。
2. 应用就绪压缩。后台摘要可能在上一轮已经完成，但结果只在 Step 边界生效，避免把 `tool_use` 和 `tool_result` 拆开。只有任务代际仍匹配的结果才会写成一条 `MessageKind::Compact` 消息和一个边界 seq，并折叠消息列表；结果过期就丢弃。
3. 采集环境。第一次组装建立环境基线；之后环境变化形成更新项，放在历史消息之后。稳定内容靠前以保住 prompt cache，变化内容靠后以减少缓存失效。
4. 加载文件夹说明书。第一个 Step 沿目录链读一次，之后缓存在 ContextManager 里。读哪些文件名是探针给的（`EnvironmentProbe::doc_names`，本产品是 `.wem/AGENTS.md`、`AGENTS.md`、`CLAUDE.md`），用户级说明书的位置也是探针给的——内核只负责「逐级找、按顺序取第一个命中、合并且封顶」这套机制。
5. 解析工具。进程级 `ToolRegistry` 按业务的 `ToolSurface` 给出的名单解析出 `AgentToolSet`。这个集合会被冻结进本次产物，模型看到的声明和后续执行使用同一份。
6. 组装 System。身份、规则、工具指南和文件夹说明书合成为 system 字段；配置了覆盖提示词时使用覆盖值。
7. 纯组装。`composer` 先把重复的只读结果折成占位，再把一条工具结果消息的总额度公平分给其中每个调用结果，修正工具调用与结果配对，清理修复后变空的消息，最后按顺序生成条目。完整结果落盘时使用结构化 artifact 引用，不受正文裁剪影响。
8. 该压就压。判据交给装配时选的 `CompactionStrategy`（见下一节与 `03-compaction-strategy.md`）：它说压哪一段，core 决定怎么压、压得够不够小。默认的 `ThresholdStrategy` 是原来的那条线——完整估算超过预算的 85% 就压，先机械折叠再摘要：整份输入还装得进窗口就挂后台摘要、本步照发，只有装不进窗口时才同步等一次。压缩没有进展时保留现状，防止死循环。
9. 更新计量。ContextManager 按环境项和消息分别重算用量。Provider 返回真实 usage 后，再用 `calibrate` 校准估算漂移。

## ModelContext

组装器的产物是 `ModelContext`，即一次 Step 发给模型的完整输入：

```rust
pub struct ModelContext {
    pub system: String,
    pub tool_set: AgentToolSet,
    pub entries: Vec<ContextEntry>,
}

pub enum ContextEntry {
    Runtime { initial: bool, content: String },
    Hook(LedgerMessage),
    Message(LedgerMessage),
}
```

system 与工具声明是字段，不是条目。它们恒在、结构上必然唯一，位置不是条目顺序的事；从前把它们做成条目、再用一条运行期校验逐条查「第一个是不是 System、第二个是不是 ToolSet」，那是把类型能保证的事写成了校验——那套校验现在没有了。

条目分两类：

| `ContextType` | `ContextEntry` | 内容 |
|---|---|---|
| `Environment` | `Runtime` | 首次工作区基线，或后续变化 |
| `Environment` | `Hook` | 本 Step 的 Hook 注入 |
| `Message` | `Message` | 用户、助手、工具结果等对话内容 |

顺序由构造方式保证：system 恒在最前（providers 只有一个 system 字段），首次 `Runtime` 基线跟在它后面，消息按顺序追加，动态更新只在最末。`ModelContext` 只有组装器一个构造点，所以「基线在前、更新在尾」不需要再校验一遍。

`ModelContext` 构造完成后不再修改：工具声明和工具执行不会在半途变成两份；模型容灾切换可以复用同一份请求；本地估算也不挂在这份产物上——占用只有一个出口（`ContextUsage::used` 与出线的那份采样），免得同一个数字有两个来源互相打架。

Provider 只需要三种投影：`system` 字段与首次 `Runtime` 合成 system；`tool_set` 提供工具声明；其余可见项按原顺序投影为消息。system 和工具声明不混入 Provider 消息列表。OpenAI、Anthropic 和 Responses 的协议差异由 Provider 客户端处理，它们消费的都是这份统一输入。

用量是本地估算，不是计费结果。它用于压缩决策和界面上的上下文占用；Provider 返回真实 usage 后，ContextManager 会用真实值校准后续判断。

## ContextView 与出线的 ContextSnapshot

`ContextView` 直接回答「下一次 Step 会带什么」。它包含当前模型、冻结的 `ModelContext`、环境与消息统计（`ContextStats`），以及 `UsageSamples`——当前占用与分账，加最近几次 provider 上报的采样。被推迟（deferred）的工具来源从 `ModelContext.tool_set` 上读。

每条样本记录 Provider 的 input、output、cache read、cache creation，以及当时上下文各组成部分的估算。样本只保存在 ContextManager 内存中，最多保留 64 条，对外展示最近 20 条；预览不追加样本，Session 冷却或 daemon 重启后清空。

预览调用 `preview`：沿用实际组装的 System、工具解析、环境差异和出口的截断与配对，但不执行压缩、不修改环境基线、不调用模型。因此观察不会改变运行状态。

出线的那份 `ContextSnapshot` 是 daemon 把 `ContextView` 投到协议形状上的产物（账本消息换成接口消息、占用按线上字段名重排）：两个名字两处形状，内核这份不认识协议。

## 压缩

压缩解决的是预算不够用，不是删除历史。账本不改写历史，只追加一条压缩消息和一个边界 seq；MessageView 换成「压缩消息 + 边界之后的消息」。

压不压、压哪一段由装配时选的 `CompactionStrategy` 回答（`Keep` / `Mask { upto }` / `Summarize { upto }`），可行性由 core 判——细节在 `03-compaction-strategy.md`。默认实现是 `ThresholdStrategy`，也就是原来那条线：用量达到预算的 85%（`ContextPolicy::compact_threshold`）就压；范围是**热区之前的全部内容**，热区边界就是范围边界。

手段只有两种，都在 core：机械折叠只丢过程（工具输出与草稿推理），正文一条不删，不花模型调用；摘要把同一段交给一个模型调用。折完够不够小由 core 实测：`Mask` 只是偏好，`after_tokens` 没落到**窗口的一半**以下（`summary_target_tokens`），就升级成摘要。策略说 `Keep` 也不是免死金牌——占用已经超过窗口时，硬上限兜底会把这一步改成摘要：策略可以不知道怎么压，装不下这件事必须有人管。

留一半的道理：热区就是压完剩下的那一段，它还要接着长。压完仍占着半个窗口以上，下一步很快就又贴到线上，等于每步压一次、缓存每步失效。

```mermaid
flowchart LR
    strat["CompactionStrategy::decide<br/>Keep / Mask / Summarize"] --> cap{"说 Keep 但占用<br/>已超过窗口？"}
    cap -- 是 --> sum["硬上限兜底：改成摘要"]
    cap -- 否 --> keep["收工：本步不压"]
    strat -- Mask --> fit{"实测折完够不够小<br/>（落到窗口一半以下）"}
    fit -- 够 --> mech["写成一条压缩消息<br/>机械折叠 + 边界"]
    fit -- 不够 --> sum
    strat -- Summarize --> gate{"摘要闸门<br/>在途 / 压不动上限 / 有没有 provider"}
    sum --> gate
    gate -- 放行 --> bg["生成摘要<br/>装不下窗口就同步等，否则挂后台"]
    bg --> apply["下一个 step 边界<br/>写入压缩消息 + 边界"]
    mech --> send["用压缩后的上下文发请求"]
    apply --> send
```

范围边界不切开「工具调用 + 其结果」：边界落在结果上时向前让位，整轮一起压。热区大小取 `max(预算 − 压缩线, 8k)`：比例由压缩线推出来（默认阈值 0.85 → 窗口的 15%），只夹下限不设上限——绝对上限跟窗口无关，1M 窗口上热区会只剩 3.2%，落点被抬到 81.8%，等于没留余量；下限只为小窗口兜底，32k 窗口的 15% 只有 4.8k，细到一个并行工具批就占满。

账本里那一条是 `HistoryAction::Compact { summary_seq, replaced_through_seq }`：产物是一条 `MessageKind::Compact` 消息，边界是一个 seq。上下文永远由「这条消息 + 边界之后的原始消息」现拼，不复制尾部；重启重放同一条规则，零推导。

摘要请求直接把「真实请求的前缀」发过去（原样消息 + 同一份 system 与工具定义），末尾加一条指令要求输出固定几节：目标、约束、进展、决定、下一步、关键上下文与 `Files touched`。这样才能命中已有的前缀缓存；重新拍平成文本会让整段历史按全价重算。

后台摘要是异步任务：进行中、待应用、压不动达上限都会拒绝再起。任务结果到达时带任务 ID，代际不匹配就丢弃，不能覆盖清空或回退后的状态。

如果压缩后用量仍高于压缩线，说明这次压缩没有带来有效收益。连续两次无收益后发出警告，并停止自动压缩；继续压大概率只是重复消耗，换更大预算的模型更合理。手动压缩仍然可以执行。

## 恢复

进程重启后，持久事实在日志里，运行期判断重新来。

装载 Agent 时，日志重放出当前 MessageView；环境重新采集；文件夹说明书重新加载；工具按当前注册表和配置重新解析；上下文额度按业务给的上限与当前模型窗口重算。后台压缩的运行中状态不落盘，未写入边界的摘要结果会丢弃，因为日志里没有这个事实，不能凭内存残留修改恢复后的消息列表。

这样恢复后的第一步与普通 Step 走同一条组装路径，不需要为「刚启动」准备另一套规则。
