# 子 Agent

主 Agent 在一条对话里干活时，可能需要同时推进另一件事：查一组依赖、读长文档、验证一个猜测，或者把当前未完成的执行转到后台。子 Agent 就是为这些场景准备的执行者。

分工作主从：主 Agent 负责交互、流转、路由，子 Agent 完成分任务并汇报。子 Agent 不走工具目录，也不在后台作业登记表（`BackgroundRegistry`）里——那张表管的是后台命令，子 Agent 是会话域的一等对象：有自己的身份、上下文、事件流和生命周期。

```mermaid
flowchart TB
    main["主 AgentRuntime"] --> spawn["spawn_agent / fork_current"]
    spawn --> entry["AgentEntry<br/>成员身份"]
    entry --> runtime["Sub AgentRuntime<br/>可选运行时"]
    entry --> log["AgentMessageLog<br/>key = agent_id"]

    runtime --> loop["AgentLoop"]
    loop --> log
    runtime --> main2["send_to_main<br/>主动消息（提问/进度/结果）"]
```

## 一、对象拆分

一个子 Agent 由四份东西组成。

| 对象                | 回答什么                           | 存在哪                            |
| ------------------- | ---------------------------------- | --------------------------------- |
| AgentEntry          | 身份、父级、名字、生命周期         | Session 成员表 + `agents` 表    |
| AgentRuntime        | 当前活体和运行状态                 | 内存；休眠时为空                  |
| AgentMessageLog       | 它的对话记录                       | `agent_messages`，键为 agent id |
| AgentRecord         | 会话级设置（`SessionAgentSettings`）与出生事实（`BirthRecord`） | `agents.config`（一段 JSON，两段各有名字） |

这样拆分的直接原因是：身份和事实要长期存在，运行现场只需要活着时存在。休眠销毁 `AgentRuntime`，不丢历史；再次派发时从事件流重建运行时。

「主还是子」是会话域自己的事实，代码里就是 `agent/agent_kind.rs` 的 `AgentKind` 与 `role_of(agent_id)`（主 agent 恒为 `main`）。内核不认识它：装配时业务按角色算出该给的东西——上下文额度取 `context_limits` 里该用的那一项（`max_tokens_for`），工具名单是哪一份（主 agent 全量减回传通道，子 agent 由 `tool_allowlist` 按派发参数算）——再把结果交进去，内核只看到两份名单、`agent_id` 与 `context_max_tokens`。

## 二、生命周期

```mermaid
stateDiagram-v2
    [*] --> Active : spawn_agent / fork_current
    Active --> Idle : 一轮完成 / stop_sub_agent（打断这一轮）
    Idle --> Active : 派发
    Idle --> Hibernated : 空闲超时
    Hibernated --> Active : 唤醒并派发
    Active --> Released : release_agent / 会话销毁
    Idle --> Released : release_agent / 会话销毁
    Hibernated --> Released : release_agent / 会话销毁
```

状态含义：

| 状态       | 含义                 | AgentRuntime |
| ---------- | -------------------- | ------------ |
| Active     | 正在执行一轮         | 在内存       |
| Idle       | 一轮完成，可继续派发 | 在内存       |
| Hibernated | 空闲过久，换出运行时 | 为空         |
| Released   | 活跃成员身份删除，日志归档 | 为空 |

成员有没有执行现场、一轮执行走到哪、落库状态，是三件事。快照里的 `run_state` 为空表示成员在休眠：运行时已释放，身份和历史保留。一轮执行的进度是 `AgentRunState`（idle / running / waiting_for_user / settled / error）。落库的 `agents.status` 另有 `interrupted`、`released` 两个终态。

配置默认值：

```text
max_sub_agents = 10
idle_timeout_secs = 300
```

两个默认值在 `agent/sessions/settings.rs` 的 `SessionSettings` 里（`max_sub_agents`、`idle_timeout_secs`）。

池上限统计 Active、Idle 和 Hibernated。到达上限时，主 Agent 需要释放一个成员，或自己执行当前工作。

## 三、两种出生方式

### spawn_agent：另起一个任务

```text
spawn_agent(task, tools?, name?, harness? | config?)
  → 分配 agent id
  → 从主 agent 派生：设置取活设置表那份，出生事实从它的运行时投影
  → 出生检查（birth_check，落 harness 配置之前一次查完）：名单在册、harness 配置不越
    主 agent 的范围、模型解得出；有 Error 当场拒（全部一次报出），Warning 留痕
  → 给了 harness 或 config 就经 harness::apply 一处落（模型与思考档进设置，
    工具名单 / 预算 / 角色说明进出生事实）
  → 派发方点名的工具收窄名单，经 tool_allowlist 算成定稿的允许名单，登记行落库
  → 创建 Sub AgentRuntime
  → 初始上下文 = 任务指令
  → 写成员表
  → 启动 AgentLoop
  → 返回 agent_id
```

`harness` 是 `wem.json` 的 `agent.harness` 段里某个配置的名字：读不到就把可用的名字列出来，不静默退回默认。字段有五个，全可缺省：`model`（必须是已注册的模型）、`thinking`（思考档，不参与「只能更紧」，模型不支持照常夹取并进自检）、`tools`（规范名或别名，`harness::check` 归一后判，`apply` 落规范名）、`prompt`（接在子 agent 的身份段之后）、`budget_tokens`。收窄不许破：工具得是主 agent 此刻可用范围的子集、预算不能比主 agent 宽，越出去当场拒，不静默夹。设计与为什么这么切见 [可装配 harness](../../03-agent-core/01-agent-core与可装配harness/01-agent%20core%20与可装配%20harness.md)。装出来的结果落在 `agents.config`（`AgentRecord`），休眠唤醒照它重建（名单是出生时定稿的那一份，重建只校验在册）。

`config` 是同一形状的内联配置，派发时当场给一份（字段同上，五个全可缺省），适合没有合适的预设、或只想改其中一两样的场合。两个参数互斥，同时给报参数错。两个来处走同一条校验与落配置的路（`agent/sessions/harness.rs` 的 check / apply），没有第二条装配路径；内联配置越界时，报错按参数名 `config` 点名。

任务描述是子 Agent 的唯一初始输入。它必须写清目标、边界和期望产出，否则子 Agent 只能猜。

`tools` 缺省继承主 Agent 的候选工具，再应用子 Agent 角色过滤。显式列表只能缩窄主 Agent 已有范围，不能扩展权限。

### fork_current：当前执行让位

```text
fork_current()
  → 克隆主 Agent 当前安全上下文
  → 原 main 变成后台子 Agent
  → 前台 main 回到空闲
  → 用户继续输入
```

spawn 是「另起一条线」，fork 是「这条线转后台，前台腾出来」，用户看到的仍是同一条会话。fork 存在的理由是响应的优先级：用户追问时不必等当前任务跑完，前台腾出来先答用户，原来的执行转到后台继续推进。

fork 发生在工具执行期间时，当前上下文可能包含尚未拿到结果的工具调用。导出 checkpoint 前会先执行与模型出口相同的工具配对修复（`agent/tools/layer/pairing.rs` 的清洗顺序），移除未闭合调用和修复后变空的消息，再交给子 Agent。

## 四、控制协议

子 Agent 控制动作由会话运行时注入，不属于工具目录：

```text
主 Agent：
  spawn_agent
  fork_current
  send_to_sub_agent
  agent_configure
  stop_sub_agent
  release_agent
  agent_list

子 Agent：
  send_to_main
```

这些动作必须以 tool call 形式发给模型，因为模型接口只有这个调用面；实现上它们是 `Runtime` 协议操作，不随 BuiltIn / MCP / Plugin 安装或卸载。

工具名单是出生事实（`agent/sessions/tool_allowlist.rs`），规则是两份名单的集合运算：

```text
主 Agent：允许名单 None（全量，跟着注册表走），拒绝名单只有 send_to_main
子 Agent：允许名单 = 清单 ∩ 注册表，按派发方点名的收窄，并上 send_to_main；拒绝名单为空
  清单 = 读 / 写 / 改 / 搜 / 跑命令 / 时间与定时 / 任务出口 / 来源自省 / 历史检索 / send_to_main
  不在清单里：spawn_agent / fork_current / release_agent / agent_list / send_to_sub_agent /
              stop_sub_agent（派发与管理）/ agent_configure（改子 agent 的设置）/
              ask_user（用户通道）
```

这几条是会话域的规矩，住在业务侧，不是内核的：内核只按出生名单做集合运算，不认识任何工具名，也不知道角色。派发方（harness 的 tools、spawn 的 tools 参数）点名能收窄子 Agent 的能力工具，但裁不掉 `send_to_main`，否则子 Agent 被收窄后就没法主动给主 Agent 发消息。出生检查（`sessions/birth_check.rs`）查名单两层：在册（`assembly::check_registered`，两份名单里每个名字都得在册，别名也认）与子 agent 的名单还得是它拿得到的（`tool_allowlist::sub_agent_can_have`）；产品的每个出生点——主 agent（`registry/birth.rs`）、派发（`subagents/spawn.rs`）、fork（`subagents/fork.rs`）、休眠唤醒（`subagents/delivery.rs`）——都调它，派发方点名的工具不在册、或在册但子 Agent 拿不到，spawn 当场报错点名，不让 agent 带着有空缺的名单出生。

子 Agent 需要用户决策时，通过 `send_to_main` 问主 Agent，由主 Agent 决定是否提问。

`stop_sub_agent(agent_id)` 打断一个正在跑的子 Agent：取消它当前这一轮、等这一轮退出、把它落回待机。它不是 `release_agent`——人还在池子里、上下文保留，之后照旧能用 `send_to_sub_agent` 派活；`release_agent` 才删除成员、腾出池位。打断后会话回一条状态通知给主 Agent（「已被主 agent 打断」）；通知只报状态，不带内容。它没在跑（待机 / 休眠）时调用是明确的错误，不静默成功。

`agent_configure(target_id, model?, thinking?)` 改一个子 Agent 的模型与思考档：`model` 与 `thinking` 至少给一项，没给的保持原样；目标按 id 或派发名寻址，与 `send_to_sub_agent` 同一套。它改的是子 Agent 的会话级设置（`SessionAgentSettings`）。模型与思考档每个 step 边界重新解析，所以正在跑的那一步照旧，下一步才用新设置，不打断；名册的模型与思考档两栏随之更新。校验与派发同一套：模型必须已注册，没注册的模型、不存在的目标当场拒并点名；思考档不参与校验，模型不支持时照常夹取并进名册。它和派发、管理一样只属于主 Agent：子 Agent 用什么模型归派发它的主 Agent 定，子 Agent 自己的出生名单里没有这个工具。单次 Run 的预算（`budget_tokens`）是出生事实，不在这里改。

## 五、通信

主 Agent 到子 Agent、子 Agent 到主 Agent 都是单向消息，不支持子 Agent 之间直接通信。

```mermaid
flowchart LR
    main["主 Agent"] -->|"send_to_sub_agent"| queue1["子 Agent 待投递队列"]
    sub["子 Agent"] -->|"send_to_main"| queue2["主 Agent 待投递队列"]
    queue1 --> subloop["子 Agent 下一个 Step"]
    queue2 --> mainloop["主 Agent 下一个 Step"]
```

消息不中断当前 Step。接收方在下一个决策边界读到它，避免拆散 `tool_use` 和 `tool_result` 配对。投递模式由发送方选（`wem-protocol` 的 `DeliveryMode`）：`Steer` 让接收方在下一个 Step 就看到，用于即时纠正；`FollowUp` 排到下一个 loop，缺省用它。

`send_to_main(message)` 是子 Agent 主动给主 Agent 发消息的通道，不等待回复：提问、阶段汇报和结果汇总都走同一个入口，系统原样投递。它是普通工具，不是结束前必须走的交付步骤——没调它也能正常结束本轮，结束后主 Agent 会收到一条回待机状态通知。若它在等主 Agent 回答，可以在发完消息后结束当前轮，主 Agent 处理后再通过 `send_to_sub_agent` 唤醒它。

主 Agent 给子 Agent 发消息时，目标状态透明分流：

```text
Running / WaitingForUser：追加指令
Idle：派发并启动
Hibernated：从事件流重建 Runtime，再派发
```

### 状态变化通知

子 Agent 的状态变化走一条通道：会话的通知总线（`NoticeBus`，`agent/sessions/notice_bus.rs`）。会话把每一种变化交给 `Notice::sub_agent_state`（正文从文案出口取），投给主 Agent；主 Agent 在下一个决策边界读到它。

四种变化都叫醒主 Agent。状态是事实枚举 `SubAgentState`，措辞只在 `PromptText::SubAgentState`（产品实现在 `DefaultPrompt`），只有这一份：

```text
Standby     一轮跑完回待机                 叫醒
Failed      一轮失败                       叫醒
Interrupted 当前这一轮被主 Agent 打断     叫醒
Released    被主 Agent 释放                 叫醒
```

通知只报状态与事实，不带摘要、失败原因，也不写用哪个工具（工具用法在工具提示词里，同一事实只写一份）。状态一变主 Agent 就知道它此刻能干什么，所以四种都叫醒。

一轮结束由谁收尾，按结局分。取消的那一轮归取消方：打断、释放、销毁各自落状态。完成和失败归成员的观察任务（`agent/sessions/session/subagents/observe.rs`）。观察任务订阅成员自己的事件流，收到 `RunSettled` 就把运行时置回待机、把状态和摘要写进 `agents` 表；这一轮没续跑才发上表里的通知（失败 → Failed，否则 → Standby），续跑时归下一轮收尾。名下还有后台任务在跑时也不发 Standby：等任务的待机不是结束，任务完成会叫醒它接着跑，通知归那一轮的收尾（否则每次任务唤醒 → 收尾都再报一条待机）；失败不受此限。内核在这里不回调业务，它只发事件。队列续跑的那一轮也发 `RunSettled`，所以观察任务同样盖住它。休眠抢在收尾前（观察任务收到 `RunSettled` 时成员运行时已释放）只补发通知、不再推名册：通知说待机，名册行是 `Hibernated`（TUI 的单元条不为休眠成员占位）——这是预期，休眠就是待机加释放现场。

需要「子 agent 结束前提醒」这类事时挂在应用层的 Stop hook 上，内核不为具体提醒开分支。

## 六、上下文与历史

子 Agent 有自己的消息窗口和事件流。主对话只看到子 Agent 主动用 `send_to_main` 发来的消息和状态通知，不直接展开子 Agent 的完整执行过程。

子 Agent 的上下文额度由 `sub_agent_max_tokens` 单独控制，并始终受当前模型窗口约束：装配时业务按 `role_of` 取这一项，交给内核的是 `context_max_tokens` 一个数，内核再与模型窗口取小。`spawn` 创建的子 Agent 从任务消息开始；`fork` 继承主 Agent 的安全上下文快照，如果快照已经超过子 Agent 额度，第一次组装会按 hard 阈值执行压缩，而不是退回主 Agent 的更大额度。

```text
主 Agent 事件流：
  用户输入
  主 Agent 回复
  子 Agent 主动发来的消息

子 Agent 事件流：
  任务指令
  每一轮模型回复
  每一次工具调用和结果
  生命周期事实
```

想看完整过程时，用 `agent.history` 读取子 Agent 的消息记录（`agent/sessions/session/roster.rs` 的 `agent_history`）。观察视图可以实时订阅子 Agent 事件，主对话窗口不被长过程占满。

## 七、观察与停止

`Session::roster()` 把子 Agent、后台命令和主 Agent 聚合成当前执行单元列表。客户端的执行单元条据此渲染。

统一控制入口：

```text
spawn_agent      派发新子 Agent（返回 id 与名字）
send_to_sub_agent 续聊：给运行中/待机的子 Agent 发新指令
agent_configure  改子 Agent 的模型与思考档：下一步生效
stop_sub_agent   打断正在跑的那一轮：回待机、上下文保留
release_agent    释放池位并移出活跃成员表
```

`task_list` / `task_output` / `task_terminate` 只服务 shell 域（后台命令），不列子 Agent（`agent/sessions/agent_tools.rs` 的模块说明）。子 Agent 是对话伙伴：发现用 `agent_list`，续聊用 `send_to_sub_agent`，打断用 `stop_sub_agent`，释放用 `release_agent`；主动发消息用 `send_to_main`，结果摘要看 `agent_list`。

`send_to_sub_agent` 只把新指令送进它的队列，不打断当前执行；要打断当前那一轮用 `stop_sub_agent`（回待机、人和上下文都留着）；`release_agent` 才释放池位并移出活跃成员表。释放后的日志仍可通过归档登记读取。

## 八、持久化与恢复

落盘位置：

```text
agents              成员登记与归档索引
agents.config       子 Agent 当前配置
agent_messages    子 Agent 对话记录
BackgroundRegistry  内存控制面（后台命令），不单独落库
```

daemon 重启时：

```text
running 子 Agent → interrupted
休眠子 Agent → 随会话装载回到 Hibernated
runtime → 不重建
```

下次派发时读取子 Agent 事件流，重建上下文和运行时；设置与出生事实读的是 `agents.config` 那一行（`agent_configure` 改过的设置随它持久化，休眠成员直接写库）。恢复的是身份与事实，不假装原执行现场仍在内存。

Session 销毁时取消子 Agent、清理成员登记和任务登记，并删除会话数据目录。

## 九、当前边界

已实施：

```text
主/子同型 AgentRuntime（内核里同一个类型，差别全在装配时给的参数）
一层子 Agent 池
spawn（含按 harness 配置装：具名预设或内联 config）/ fork / release
stop_sub_agent 打断当前一轮
agent_configure 运行中改子 agent 的模型与思考档
单向通信
Idle / Hibernated / 唤醒
独立事件流
agent_list 观察、release_agent 停止
roster 聚合
```

刻意不做：

```text
子 Agent 再派生子 Agent
子 Agent 之间直接通信
子 Agent 直接 ask_user
把子 Agent 归入工具来源
把子 Agent 完整上下文塞进主对话
```
