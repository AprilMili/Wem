# API 参考：客户端怎么跟内核说话

## 怎么连、说什么话

**传输层是 WebSocket**，端点是 `ws://127.0.0.1:<port>/ws`；另外有三个 HTTP 地址：`GET /api/v1/health` 探活，`GET /assets/{workspace}/{doc_id}/{asset_id}` 取文档资源，`GET /file?path=<绝对路径>` 取磁盘上任意一份文件的原始字节（图片、PDF 的查看通道）。WS 两边说的话按 JSON-RPC 2.0 编解码。

`GET /file?path=`：绝对路径先 `canonicalize`，拒绝目录，过与 `fs.read` 同一个 `read_file` 权限门（没有文件夹参数，拿文件自己的父目录当引擎目录）；`Content-Type` 按扩展名（图片、PDF、常见音视频，认不出给 `application/octet-stream` + `X-Content-Type-Options: nosniff`），`Content-Length` 必给，`ETag: "<mtime>-<len>"` + `Cache-Control: no-cache`（带 `If-None-Match` 回 304，文件改了自然失效）；不做 `Range`。它和 `/assets` 共用一道来源闸门：不带 `Origin`（`<img>`、`<iframe>` 导航、本机工具）放行，带了的只放行回环 `http(s)`、`file://` 与 `null`，外部来源回 403；放行的回环来源回写 `Access-Control-Allow-Origin`（开发期渲染页在 vite 端口、daemon 在另一端口）。

**能不能连由协议版本决定**：`health` 与 `server.info` 一起回 `protocol_version`（`wem-protocol` 的 `PROTOCOL_VERSION`）。协议版本相同就能连，不同才拒绝并提示重启 daemon；`version` 是构建哈希，只回答「你跑的是哪一版」，不参与判定——两边各自重编译过、构建哈希不同，协议没变就仍然兼容。

daemon 只监听**回环地址**，握手时再校验 `Origin`。没有 `Origin` 的本机 Node 客户端（TUI、VSCode 扩展宿主等）放行；带 `Origin` 的，只有能解析成回环 host 的 `http(s)` 来源才放行，`file://`、`null`、`vscode-webview://` 和其他来源一律拒绝。这道校验防的是「随便一个网页在后台偷偷连上你本地内核」：服务跑在本机，不等于谁都能连。

Electron 生产窗口用 `loadFile` 打开，页面来源是 `file://`。主进程只对发往固定 daemon `/ws` 的那次 WebSocket 握手把 `Origin` 改写成 `http://127.0.0.1:<daemon 端口>`（生产 6809、开发构建 6810，见 `default_port`），同时禁止生产页跳转和新建外部窗口。daemon 这边仍只执行同一条回环 `http(s)` 规则，不为 `file://` 或 `null` 开口子。VSCode webview 不直连 daemon：它通过 `postMessage` 把消息交给扩展宿主，由扩展宿主用无 `Origin` 的本机 WebSocket 连接。

### 发来发去的消息只有三种形状

一帧消息必定是下面三种之一。

**请求**，客户端发给 daemon 的。它带一个 `id`（自增整数就行），daemon 回话的时候用同一个 `id` 对上号：

```json
{ "jsonrpc": "2.0", "id": 7, "method": "session.send", "params": { … } }
```

**应答**，daemon 回给请求方的。`result` 和 `error` 只会出现其中一个：

```json
{ "jsonrpc": "2.0", "id": 7, "result": { … } }
{ "jsonrpc": "2.0", "id": 7, "error": { "code": -32602, "message": "参数错误: …" } }
```

**通知**，daemon 主动推的。它**没有 `id`**，不需要应答，单向：

```json
{ "jsonrpc": "2.0", "method": "agent.event", "params": { … } }
```

后面讲每个方法时，只讲它的 `params`（请求参数）和 `result`（返回体）：信封的形状是固定的，不再重复。下面示例的 JSON 里出现的 `//` 是**给读者看的注释**（说明类型、是否必填、什么意思），它不是协议的一部分。

### 消息体里的 `Message` 长什么样

会话里存的一条消息（`MessageView`）由四样组成：`role`（给模型时站哪边，`user` 或 `assistant`）、`kind`（类别，字符串标签：机制上要辨的三档是 `conversation`、`compact`、`notice`，其余是业务自己的标签原文，如 `sub_agent`、`task`、`task_progress`、`timer`）、`content`（一组内容块）、`created_at_ms`（时间戳）。发给模型之前，它被投影成「角色 + 内容块」的 `ModelMessage`，角色只有 `system`、`user`、`assistant` 三种。

内容块有五种：

| 块              | 字段                           | 装什么                                                                                                                        |
| --------------- | ------------------------------ | ----------------------------------------------------------------------------------------------------------------------------- |
| `text`        | text                           | 正文文字                                                                                                                      |
| `thinking`    | text                           | 思考过程，只出现在 assistant 消息里                                                                                           |
| `tool_use`    | id、name、input                | 模型想调的一个工具；`id` 是这次调用的编号                                                                                   |
| `tool_result` | tool_use_id、content、is_error | 一次调用的结果，挂在 `role: user` 的消息里；`tool_use_id` 指回发起它的那次 `tool_use`，`content` 是块数组（只能装 text 和 image） |
| `image`       | path                           | 一张图，只存文件路径                                                                                                          |

工具调用的结果在本机的消息模型里是 `role: user`、`kind: conversation` 的一条消息，发给模型时并入**一条 user 消息**（Anthropic Messages 接口的规矩：工具结果以「用户」身份喂回模型）。序列化用标签式（`{"type": "text", "text": "…"}`），与原接口的内容块格式一致。

### 出错时返回的错误码

`error.code` 取下面几个值之一，`error.message` 是一句人话描述。另有一个 `-32601`，表示 daemon 不认识这个方法名。

| 码         | 什么时候出现                                   |
| ---------- | ---------------------------------------------- |
| `-32700` | 发过来的不是合法 JSON（认不出请求的 id，回包的 `id` 是 `null`） |
| `-32602` | 参数错：字段缺失、类型不对、取值非法（`fs.*` 写操作的撞名、越界与权限门拒绝也走它） |
| `-32603` | 服务端内部错误（含 `fs.delete` 回收站与直接删除都失败） |
| `-32001` | 引用的东西不存在（会话 id、文档 id、块 id、`fs.*` 的父目录等） |
| `-32002` | 要改的东西在调用方读过之后被别人改过。重读之后再改              |
| `-32004` | 要打开的东西还没有初始化（文件夹在，但它还不是工作空间）       |

### 两条容易搞错的规矩

**一、实时数据必须显式订阅。** 客户端先订阅 Session 元数据，再分别订阅需要的 Agent 流；daemon 不会把其他会话或其他 Agent 的事件广播给这条连接。请求应答以及 `document.*` 通知仍按各自通道送达。

**二、发出消息不等于拿到结果。** 下面的 `session.send` 只回一句「收到了」，真正的回复内容通过 `agent.event` 通知推回来。这是异步的：一次回复可能持续几秒到几分钟，中间会夹杂工具调用、审批请求等等。

### 连上之后通常先做什么

连上之后一般会先调一次 `server.info`，它给回两个版本号：`version` 是构建标识（内核改了代码不重启，靠它发现连着的还是旧的），`protocol_version` 用来判断两端还能不能对话。

---

## 会话生命周期 — `sessions.*`

会话（session）就是一次对话，也是 agent、历史、排队输入的归属边界。这一组方法管会话本身：建立、列举、打开、冷却、销毁，以及运行中切模型。先在这里把会话开出来，才谈得上往里发消息。

### `sessions.create` — 新建一个会话

建一个新会话并返回它的 id。客户端首次进入、或用户点了「新建」的时候调它。请求里的可选字段覆盖服务端的缺省，分两家：`model` / `temperature` / `thinking` / `enabled_sources` / `global` 是主 agent 的会话级设置（运行中可改）；`system_prompt` / `folder` / `allowed_tools` 是出生事实（出生时定下、之后不改；不给 = 默认身份段、daemon 的工作目录、全部工具）。

**请求参数**

```json
{
  "model": "deepseek-chat",         // string，可选：这次会话用哪个模型
  "temperature": 0.7,               // number，可选：采样温度
  "system_prompt": "你是…",          // string，可选：自定义系统提示
  "folder": "L:/proj",              // string，可选：会话归属的文件夹（绝对路径；不给 = 全局助手）
  "allowed_tools": ["read_file"],   // string[]，可选：主 agent 的允许名单（出生事实）；空数组等于没点名
  "enabled_sources": ["mcp:github"], // string[]，可选：创建时启用的可选来源
  "global": false,                  // bool，可选：true = 全局助手会话（folder 归 null）
  "thinking": "high"                // "off" | "low" | "medium" | "high"，可选：会话级思考档位
                                    //   不给 = 跟随下层；四层与夹取规则见 ../08-agent-service/03-model-endpoints/01-endpoints-and-selection.md
}
```

**返回体**

```json
{ "session_id": "s1" }
```

拿着这个 id，才能去调后面所有 `session.*` 方法。

### `sessions.list` — 列举会话

列出会话摘要，给「恢复会话」面板用。可以按文件夹目录过滤。

**请求参数**

```json
{ "folder": "L:/proj" }            // string，可选：只看这个文件夹下的会话；不传 = 看全部
```

**返回体**

```json
{ "sessions": [
  { "id": "s1", "title": "修一下测试", "updated_at": "1727…", "message_count": 12, "folder": "L:/proj" }
] }
```

每条都是一个摘要：id、标题、最后更新时间、消息条数、所属文件夹。`folder` 有可能不出现，那表示这是一个全局会话。

### `session.subscribe` — 打开会话并建立元数据订阅

原子返回会话元数据、roster、排队输入和主 Agent 的 `AgentSnapshot`。调用方拿到快照中的游标后再接收后续事件；不存在的会话返回 `-32001`。

**请求参数**

```json
{ "session_id": "s1" }
```

**返回体**

```json
{
  "session_id": "s1",
  "folder": "L:/proj",
  "roster": { "main_agent": {}, "sub_agents": [], "tasks": [] },
  "queued_inputs": [],
  "main_agent": {
    "agent_id": "main",
    "history": { "entries": [], "next_cursor": null },
    "stream_epoch": "…",
    "last_seq": 42
  }
}
```

历史来自 `AgentMessageLog` 的原始记录；模型上下文不会通过这个响应泄露。

`roster` 的每一行带 `readiness`：装配自检的发现，空数组表示都过了；每项是 `{ "level": "error"|"warning", "message": "…" }`（`error` = 跑不起来，`warning` = 跑得起来、第一次用到那一块才会碰壁）。只有主 / 子 agent 行会填，任务行恒为空。`session.metadata` 通知里的 roster 是同一份。

主 / 子 agent 行还带生效的思考档位，三个字段：

| 字段 | 取值 | 含义 |
|---|---|---|
| `thinking` | `"off"` / `"low"` / `"medium"` / `"high"` | 这一行下一轮真正用的档。总有值，没有「没指定」 |
| `thinking_source` | `"session"` / `"model"` / `"endpoint"` / `"global"` / `"clamped"` | 这一档从哪来：四层里第一个指定了的；`clamped` = 要的档模型不支持，被夹到了最近的可用档 |
| `thinking_levels` | 上面的档位数组 | 当前模型能选的档，`off` 恒在排头；客户端选档只在里面循环。不思考的模型只有 `off` |

任务行不跑模型，记 `off`、`global`、`["off"]`。`clamped` 不分层：全局默认被模型适配成能用的档也照实标。`main_agent.config`（`AgentConfigView`）只放会话级设置那一层的事实，三个字段：`model`（设置里写的名字，空串 = 跟随全局默认）、会话级思考档位 `thinking`（`"off"` / `"low"` / `"medium"` / `"high"` 或 `null`；`null` = 跟随下层，与 `sessions.set_model` 的显式 null 同义）、`enabled_sources`（已启用的可选来源 id）。出生事实（工作目录、预算、工具名单、身份段）不在这里，也不经任何方法回显。生效档位、来源、可选档只在名册行上，不在设置里重复一份。

### `sessions.destroy` — 销毁会话

把会话从内存里卸载、从数据库里删掉，连同它名下所有子 agent 的执行记录一起。用户点「删除会话」的时候调用。

**请求参数**

```json
{ "session_id": "s1" }
```

**返回体**

```json
{ "ok": true }     // true = 确实销毁了一个会话；false = 本来就没有（幂等，不算错）
```

### `sessions.set_model` — 切换模型 / 思考档位

运行中换模型，或者调思考档位。两个字段可以只给其中一个。换模型可以指定目标 agent（子 agent 也行），下一步生效，不打断正在进行的这次模型调用。

**请求参数**

```json
{
  "session_id": "s1",
  "agent_id": "a1b2c3d4",     // string，可选：目标 agent（id 或派发时给的名字）
                              //   省略 = 主 agent
  "model": "deepseek-chat",   // string，可选：新模型名
  "thinking": "high"          // "off" | "low" | "medium" | "high" 或 null，可选：思考档位（会话级，只作用于主 agent）
                              //   一个档位 = 设成这个档；显式 null = 跟随下层
}
```

**返回体**

```json
{ "ok": true }
```

改完名册立刻推一次 `session.metadata`：行的 `thinking` / `thinking_source` 是合流之后的样子，不必等下一轮。模型不支持的档不拒绝——存下要的档，按夹取后的档生效，`thinking_source` 写 `clamped`。

**错误**：以下情况返回 `-32602`：两个字段都没给、`thinking` 给了非法值、`agent_id` 与 `thinking` 同时出现（档位是会话级，与「切某个子 agent 的模型」不是一个作用对象）、模型未注册、找不到该 agent。

---

## 实时订阅 — `session.subscribe` / `agent.subscribe`

每条 WebSocket 连接可以同时持有多个订阅。Session 订阅推送 roster 与队列；Agent 订阅推送单个 Agent 的有序事件流。两者都不持久化，断线重连后由客户端重新建立。

### `session.unsubscribe`

请求：`{ "session_id": "s1" }`<br>
返回：`{ "ok": true, "cancelled": true|false }`。

### `agent.subscribe`

请求：

```json
{
  "session_id": "s1",
  "agent_id": "main",
  "cursor": null,
  "limit": 100
}
```

`cursor` 用于加载更早历史；首拉省略。返回 `AgentSnapshot`，其中包含当前运行状态、完整审批/提问载荷、历史尾部、`stream_epoch` 和 `last_seq`。

后续通知是 `agent.event`：

```json
{
  "session_id": "s1",
  "agent_id": "main",
  "epoch": "…",
  "seq": 43,
  "event": { "type": "text_delta", "text": "好" }
}
```

`seq` 只在同一 `epoch` 内单调。客户端断线或发现游标不连续时重新订阅并替换快照；实时 token 事件不做补发。

### `agent.unsubscribe`

请求：`{ "session_id": "s1", "agent_id": "main" }`<br>
返回：`{ "ok": true, "cancelled": true|false }`。

### `agent.history`

请求带 `session_id`、`agent_id`、可选 `cursor` 和 `limit`，返回 `AgentHistoryPage`。历史展示保留原始消息与压缩、清空、回退、`run_ended` 边界。

### `agent.context`

请求带 `session_id` 和 `agent_id`，返回该 Agent 下一次 Step 的 `ContextSnapshot`。这个预览使用当前 MessageView、最新 System、当前工具声明和环境状态完成只读组装；不执行压缩，不提交环境基线、文件夹说明缓存、用量或压缩状态，也不调用模型。返回的形状与内核的 `ContextReport` 一一对应：`used` 是占用的分类（`total` 是校准后的数，五个分类是本地估算的分账），`budget_tokens` 是这一步的硬上限，`segments` 按请求顺序分段，`history` 是压缩历史，`warnings` 是压不动、被推迟这一类事实的字句，`recent_usage` 是最近几次服务商上报的采样；`step` 为 null（预览不对应任何一步），`generation` 是取这份快照时的上下文代数（比客户端最近收到的 `context_changed` 旧就是一份迟到的报告）。条目正文取自预览的组合产物。

```json
{
  "session_id": "s1",
  "agent_id": "main",
  "model": "deepseek-chat",
  "step": null,
  "generation": 7,
  "entries": [
    { "type": "system", "payload": "You are Wem..." },
    {
      "type": "tool_set",
      "payload": {
        "generation": 7,
        "tools": []
      }
    },
    {
      "type": "runtime",
      "payload": {
        "initial": true,
        "content": "workspace: L:\\project"
      }
    },
    { "type": "message", "payload": { "role": "user", "kind": "conversation", "content": [], "created_at_ms": 0 } }
  ],
  "stats": {
    "environment_count": 3,
    "message_count": 1,
    "message_by_kind": [["conversation", 1]]
  },
  "used": {
    "system": 1200,
    "total": 41900,
    "environment": 300,
    "tools": 8400,
    "summary": 0,
    "messages": 32000
  },
  "budget_tokens": 200000,
  "compact": "idle",
  "recent_usage": [],
  "segments": [
    { "type": "system", "payload": { "source": "default", "tokens": 1200 } },
    { "type": "tools", "payload": { "sources": ["core"], "count": 12, "tokens": 8400, "deferred_sources": [], "over_budget": false } },
    { "type": "environment", "payload": { "initial": true, "tokens": 300 } },
    { "type": "messages", "payload": { "start": 0, "count": 1, "tokens": 32000, "artifacts": [] } }
  ],
  "history": { "folded_messages": 0, "summaries": 0, "last": null },
  "warnings": []
}
```

`entries` 是按实际装配顺序排列的完整输入。顶层只有 `environment` 和 `message` 两类：System、ToolSet、Runtime 属于环境；用户、助手和工具结果属于消息。System 和 ToolSet 是固定前缀，运行期变化只能追加为 Runtime。`stats` 只统计环境项和消息，`used` 按全部输入分项计量。休眠中的子 Agent 没有运行时，因此无法生成下一次 Step 的上下文预览。

---

## 会话内操作 — `session.*`

这一组方法都是在某个会话里干活时用的：发消息、中止、回答审批、回退快照、检索历史、管后台任务。它们都作用在某个会话上，所以**每个都要带 `session_id`**，下文的参数示例里不再重复解释。

### `session.send` — 发消息、起一轮

你打字回车，客户端就调它。**它只把消息交出去，回复内容不从这里返回**：真实回复由 `agent.event` 通知推回来。

**请求参数**

```json
{
  "session_id": "s1",
  "message": "修一下测试",         // string，必填：用户输入
  "request_id": "req-1",          // string，可选：幂等键。同一个 id 重复发不会起两轮（网络重试安全）
  "delivery": "follow_up",        // string，可选，协议缺省 follow_up：忙的时候怎么投递
                                  //   steer     = 模型下一个 step 就能看到（适合中途纠正）
                                  //   follow_up = 当前循环收尾后再处理（适合「顺带再做一件事」）
  "attachments": ["shot.png"]     // string[]，可选：图片文件路径（多模态输入）
}
```

**返回体**

```json
{ "ok": true }     // 只是「已受理」，不代表回答完成
```

### `session.send_to_sub_agent` — 给子 agent 发消息

当你在界面里「观察」某个子 agent、并给它发话的时候用它，话直接送到那个子 agent 手上；给主 agent 说话走 `session.send`。

**请求参数**

```json
{
  "session_id": "s1",
  "agent_id": "helper",     // string，必填：子 agent 的 id 或名字
  "message": "换个思路"      // string，必填
}
```

**返回体**：`{ "ok": true }`

### `session.abort` — 中止当前这轮

用户按 Ctrl+C 的时候调它。中止是幂等的：即使当前没在跑，也返回成功。它是请求不是同步动作：答复只表示信号已经发出，这一轮的结束看 `run_settled`；这期间 `agent.event` 会来一条 `phase_changed(cancelling)`，界面据此显示「取消中」。

**请求参数**：`{ "session_id": "s1" }` · **返回体**：`{ "ok": true }`

### `session.clear` — 清空对话上下文

把历史清掉、开一段新对话，但**保留这个会话本身**（id 不变、设置不变）。它和 `sessions.destroy` 的区别：destroy 把整个会话删掉；clear 保留会话本身，只清空里面的历史。

**请求参数**：`{ "session_id": "s1" }` · **返回体**：`{ "ok": true }`
**错误**：`-32602` 会话不存在。

### `session.compact` — 手动压缩上下文

把长历史压成一段摘要，腾出上下文预算。它和自动压缩走的是同一条管线，只是这里是手动触发（用户敲 `/compact`）。

答复是立即的，只表示接受或拒绝。接受返回 `{ "ok": true }`，压缩随后在 daemon 里进行，摘要要调一次模型，可能持续几十秒。拒绝返回 `-32602` 和原因（会话正在运行或压缩中、还有排队输入、会话正在关闭、会话缺少主 agent 配置或压缩用的模型路由解析不了），拒绝时什么都没发生。

结果不在答复里，经 `agent.event` 送达：成功是一条 `system_notice`，正文是「上下文已压缩：旧对话收进摘要，窗口已释放」；失败是一条 `error`，正文是「压缩未完成：原因（上下文与记录未改动）」，原因是原文，比如摘要超时、网络错误、工作单元太少。客户端不要等答复来出结果行，按这两条事件显示。

**请求参数**：`{ "session_id": "s1" }` · **返回体**：`{ "ok": true }`

### `session.dequeue` — 撤回排队中的输入

忙的时候，用户发的消息会排队等这轮结束。这个方法把某条排队的消息**撤回**、拿回它的原文，好让用户改一改再重发（对应界面上的 Alt+↑）。

**请求参数**

```json
{ "session_id": "s1", "id": "q1" }     // id = 那条排队消息的 id（来自 InputQueued 事件，见「通知」）
```

**返回体**

```json
{ "text": "被撤回的原文" }
```

### `session.permissions` — 看当前权限规则

列出这个会话里生效的权限规则（哪些工具允许、哪些拒绝），deny 那一组排在前面。给「权限」面板用。

**请求参数**：`{ "session_id": "s1" }` · **返回体**：`{ "rules": [ /* PermissionRule[] */ ] }`

### `session.resolve_permission` — 回答权限审批

agent 要执行敏感操作（跑命令、写文件）的时候会停下来等你批。每次等待都会在
`agent.event` 里发一条 `permission_required`，其中的 `approval_id` 全局唯一。
这个方法把用户的选择发回去，agent 才继续；`approval_id` 必须原样回传，daemon
据此精确找到主 agent 或对应子 agent 的挂起槽，不会按“第一个待审批”猜测。
决策有四种：

**请求参数**

```json
{
  "session_id": "s1",
  "approval_id": "6e4a2f9c8b7d4e10a3f15c2d9e8b7a61",
  "decision": { "action": "allow_once" }
  // decision 是下面四种之一：
  //   { "action": "allow_once" }                        这次允许
  //   { "action": "allow_always", "rule": { … } }       允许并记住这条规则
  //   { "action": "deny" }                              这次拒绝
  //   { "action": "deny_always", "rule": { … } }        拒绝并记住这条规则
}
```

**返回体**：`{ "ok": true }`

**错误**：缺 `approval_id`、该 id 不存在、已处理、不属于此会话，都返回 `-32602`。

### `session.resolve_question` — 回答提问

agent 用 ask_user 工具向你提问的时候（比如让你从几个选项里选一个），界面会弹出面板，用户答完就调它。回执整体是一个 `QuestionReply`：每题一条答案，外加这次提问的结束方式。

**请求参数**

```json
{
  "session_id": "s1",
  "reply": {
    "answers": [
      { "id": "scope", "selected": [0], "custom": null }
      // 每道题一项：id 是问题 id（不是题号，跳题也不会错位）
      // selected = 选中的选项下标；custom = 「其它」自由文本（没用就 null）
    ],
    // resolution 是这次提问怎么结束的，可省略（缺省 answered）：
    //   answered = 用户作答，auto = 超时按推荐项自动继续，dismissed = 用户放弃
    "resolution": "answered"
  }
}
```

**返回体**：`{ "ok": true }`

### `session.rewind_points` — 列出可用的对话回退点

返回当前有效历史里用户可选的回退边界。每个点带 opaque `id`、类型、时间、标题；如果这个边界绑定了该轮编辑快照，还会带 `snapshot_point` 和涉及的文件列表。

**请求参数**：`{ "session_id": "s1" }`

**返回体**

```json
{
  "points": [
    {
      "id": "seq-12",
      "kind": "user_message",
      "created_at": "2026-10-30T10:30:00Z",
      "label": "用户：帮我修失败的主干测试",
      "snapshot_point": "176...-a1",
      "files": ["src/main.rs"]
    }
  ]
}
```

`kind` 是 `user_message` 或 `assistant_message`。客户端不解析 `id` 的编码，只把它原样传给执行接口。

### `session.rewind_conversation` — 回退当前对话

把当前有效历史折回 `session.rewind_points` 返回的某个边界。若该边界绑定编辑快照，daemon 会先保存当前文件状态，再恢复对应快照，并追加系统消息告知模型。

**请求参数**

```json
{
  "session_id": "s1",
  "point_id": "seq-12",
  "reason": "tui rewind"
}
```

**返回体**：`{ "ok": true }`

**错误**：会话不存在、回退点已失效、会话仍在运行、还有排队输入 / 待审批 / 待提问 / Running 后台任务 / 未释放子 agent 时返回错误。

### `session.search` — 在会话历史里检索

按关键词搜这个会话的历史消息（`/search`）。

**请求参数**

```json
{ "session_id": "s1", "query": "关键词", "limit": 30 }     // limit 可选，缺省 30
```

**返回体**：`{ "hits": [ … ] }`

### `session.task_output` — 读长任务的输出

后台命令（长任务）的输出是流式的，这个方法支持**从某个位置接着读**：`offset` 是字符起点，第一次不传（从头读），之后传上一次已经读到的位置。

**请求参数**

```json
{ "session_id": "s1", "task_id": "t1", "offset": 0 }     // offset 可选，省略 = 从头
```

**返回体**：`{ "output": "…", "has_output": true }`

`has_output=false` 表示当前没有可追加的新输出；客户端应保留空态或现有内容，不把提示文本追加进输出流，也不推进 `offset`。

### `session.task_terminate` — 终止长任务

**请求参数**：`{ "session_id": "s1", "task_id": "t1" }` · **返回体**：`{ "stopped": true }`

### `session.update_context` — 更新会话的上下文

把「用户当前在 IDE 里打开的文件、选中的代码」这类信息告诉内核，agent 下一轮就能把它算进去。

**请求参数**：`{ "session_id": "s1", "context": { /* UserContext */ } }` · **返回体**：`{ "ok": true }`

---

## Agent 级 — `agent.*`

这一组按 agent 分两种：会话里的（订阅它的事件流、读它的历史与上下文、取消子 agent），和整个进程共享的（模型列表、运行统计、全局模型配置）。

### `agent.model.list` — 可用模型列表

**请求参数**：`{}` · **返回体**：

```json
{
  "models": [
    {
      "model": "glm/glm-5.3",              // 选择串 <端点 id>/<模型>：直接显示、选中后原样发回；同名模型声明在多个端点时各占一条，按字典序
      "thinking_levels": ["off", "low", "medium", "high"], // 这个模型能选的档：关闭恒在排头；不思考的模型只有 ["off"]
      "thinking": "medium"                 // 会话不设档（跟随下层）时这个模型的生效档，已按支持集夹取
    }
  ],
  "model": "glm/glm-5.3"                   // 这一版的默认选择串（<端点或路由>/<模型>；没配时是第一条已注册模型的名字）
}
```

### `agent.stats` — 统计快照

运行统计（调用次数、token 用量等），给统计面板用。

**请求参数**：`{}` · **返回体**：`{ "stats": { /* StatsSnapshot */ } }`

### `agent.config.read` — 读模型配置

读全局的模型配置，给「配置」界面用。**密钥已经打码**（形如 `***abcd`，只留尾四位）：端点的 `api_key`，以及 MCP server 的 `env` / `headers` 值。明文永远不会离开内核。

**请求参数**：`{}` · **返回体**：`{ "agent": { /* model / endpoints / routes / compaction / max_tokens 等 */ } }`

### `agent.config.write` — 写模型配置

写全局的模型配置。它是**合并式**的：只覆盖它管的字段（`model`、`endpoints`、`max_tokens`，以及 `mcp_servers`），配置文件里其它内容（用户手写的 hooks 等）原样保留；写盘是原子的（先写临时文件再改名），不会出现半个文件。

`[agent].model`（以及 `compaction.model`）的写法、解析与报错见 [端点与选择](../08-agent-service/03-model-endpoints/01-endpoints-and-selection.md)；写错在写盘时就被拒，不等到第一轮。它改的是下一轮交出去的那个模型接口对象，不改变线形状。

模型能力里的 `tool_updates`（`none` / `addition_only`，不写 = `none`）只有 `responses` 协议的端点能写 `addition_only`；别的协议这么写，整份拒绝，错误里点名模型、端点与协议。

`mcp_servers` 在落盘前会校验，不合法就整份拒绝、文件一个字节不动：名字空或重复、既没有 `url` 也没有 `command`、`url` 不是 `http(s)`、header 名或 `env` 键名不合规、名字里含 `__`（工具名按 `mcp__{server}__{tool}` 拼，会歧义）或含 `:`（来源标识按 `mcp:{server}` 拼，失败原因会挂到别人的键上）。通过之后热重载自己连上，不需要重启。

API key 按三种值区分：传回**打码值**（`***` 开头）= 没改，内核按端点的 id 找回旧的真 key；传**空串** = 清掉明文，改用 `env_key`；传**其它值** = 当作新 key。MCP 的 `env` / `headers` 值同一条规则，只是还原时按 server 名 + 键名找旧值：找不到（新 server、已有 server 上新写的键）就整份拒绝，`***` 绝不会落进配置。判断「是不是打码值」只有 `wem-daemon/src/config/validate.rs` 的 `is_masked_key` 一处实现；前缀本身是两端约定，常量 `MASKED_KEY_PREFIX` 在 `wem-protocol/src/settings/secrets.rs`，由 gen-ts 生成成两个前端的 `generated/protocolConstants.ts`，客户端从这里取，格式改一处就够。

**请求参数**

```json
{ "agent": { "endpoints": [ … ], "model": "deepseek/deepseek-chat", "max_tokens": 8000 } }
```

**返回体**：`{ "ok": true, "model": "deepseek/deepseek-chat", "provider_count": 2 }`

### `agent.mcp.status` — 哪些 MCP server 现在不可用、为什么

只读。返回配置里每个连不上的 server 及其最近一次失败原因（缺环境变量、端口拒绝、握手失败等）。连上的、以及这次连上之后又恢复的，不出现在里面。

**请求参数**：`{}` · **返回体**：`{ "failures": { "github": "缺环境变量 GITHUB_TOKEN" } }`

配置文件里的内容走 `agent.config.read`（`agent.mcp_servers` 就在里面），运行时状态只在这里，两者不混。

### `agent.endpoint.models` — 从模型端点（如 DeepSeek、Anthropic）拉模型列表

对应配置界面上的「拉取」按钮。用它当前的地址和 key 去问服务商有哪些模型，顺便这也当了一次连接测试：**拉成功就说明地址和 key 都配对了**。

**请求参数**

```json
{ "provider": { "id": "deepseek", "protocol": "chat", "base_url": "https://…", "api_key": "…" } }
// protocol ∈ "chat" | "responses" | "anthropic_messages"；api_key 可传打码值
```

**返回体**：`{ "models": [ … ] }`

### `agent.cancel` — 取消子 agent

停掉一个还在跑的子 agent。

**请求参数**：`{ "session_id": "s1", "agent_id": "helper" }` · **返回体**：`{ "ok": true }`

---

## 知识库 — `workspaces.*` / `documents.*` / `folders.*` / `blocks.*` / `assets.*`

这一组管知识库的文档。一篇文档是一棵块树：段落、标题、列表、代码块都是树上的块，列表项挂在列表下面。打开一篇文档，一次拿回整棵树。改它有四个操作，每个操作做完，把新的树和新的版本号一起交回来，客户端不用自己算改动落在了哪里。

文档靠文件夹分层。文件夹是相对工作空间根的路径，用斜杠分隔，根上的文档在空串里。客户端不需要知道文件名。文件名由标题决定，改标题时 daemon 自己改文件名。

### 改动可以带版本号

会改动文档的请求都可以带 `version`，是调用方上一次拿到的版本号。带了它，而文档在此之后被别人改过，请求被拒绝，回 `-32002`。客户端收到它就重新打开这篇文档，再决定要不要重做。

人的操作不带它，按锚点生效：锚点还在就做成，锚点没了回 `-32602`。AI 的操作应该带它。

### 树和它的类型

块树、位置、改动这几种形状从协议类型生成到前端的 `generated/` 目录，字段以那里为准。下面用到三个：

- `DocTreeView`：一篇文档。`id`、`type`（恒为 `doc`）、`title`、`props`、`children`。
- `BlockNodeView`：一个块。`id`、`type`、`content`、`ref`、`props`、`children`。`type` 的取值是 snake_case，和块模型里的类型名一致。
- `Position`：把一个块放到哪里。`parent` 是要挂进去的父块，不给就是文档根。`after` 和 `before` 是同一层里的锚点，都不给就排到最后。

每次打开或改完拿回的是 `DocumentSnapshot`：`{ "document": DocTreeView, "version": "…" }`。

### 工作空间 — 初始化和打开

这一组用两种寻址。`workspaces.init` / `workspaces.open` / `workspaces.discover` 带一个文件夹的 `path`；`documents.open_file` / `documents.save_file` 带一个 `.wemd` 文件的 `path`（它们管不在知识库里的单文件）；`blocks.to_markdown` / `blocks.from_markdown` 只做换算，什么都不带。其余方法带 `workspace`，值是打开工作空间时 daemon 给的句柄，形如 `s1`，`folders.*` 同时带句柄和相对工作空间根的 `path`；`workspaces.list` 不带参数。句柄只在这一个 daemon 进程里有效，重连之后重新列一遍。下面示例只在 `documents.list`、`folders.*` 和 `workspaces.close` 里写出 `workspace`，其余带句柄的方法省略它。

**`workspaces.init`**：`{ "path": "L:\\笔记" }`，一个已经存在的文件夹。返回 `{ "workspace": { "id": "s1", "root": "L:\\笔记", "name": "笔记" } }`。Wem 在这个文件夹里建一个 `.wem` 目录，放索引和一条忽略规则，别的什么都不写。已经初始化过的文件夹什么都不写，直接打开，所以重复调用是安全的。`-32602` 文件夹不存在，或者不是一个文件夹。

**`workspaces.open`**：`{ "path": "L:\\笔记" }`，一个已经初始化过的文件夹。返回形状同上。这个文件夹已经打开着，交回原来的句柄。没初始化过回 `-32004`，界面凭它提示「在这里初始化工作空间」；打开不往文件夹里写任何东西。

**`workspaces.list`**：无参数。返回 `{ "workspaces": [ … ] }`，按路径排。

**`workspaces.discover`**：`{ "path": "L:\\代码" }`，一个文件夹。返回 `{ "workspaces": [ { "path": "L:\\代码\\笔记", "name": "笔记" } ] }`，在这个文件夹的树里找到的全部带 `.wem` 的子文件夹，按路径排；根自己不算，只找它里面的子文件夹，根上遗留 `.wem` 也不当作知识库。点开头的和 `node_modules`、`target` 这类文件夹不翻；被 `.gitignore` 忽略的照翻（笔记文件夹常被顺手写进忽略）。翻到 50000 个条目就收手，交回已经找到的那些。只找，不打开它们，交回的路径可以直接给 `workspaces.open`。一个都没有就是空数组。`-32602` 文件夹不存在，或者不是一个文件夹。

**`workspaces.close`**：`{ "workspace": "s1" }`，一个打开着的句柄。返回 `{}`。关掉这个工作空间：停掉文件夹监听、等在手上的改动做完再关索引，打开记录 `workspaces.json` 里同步去掉它，下次启动不再恢复。关掉之后这个句柄不再有效；再打开同一个文件夹要重新开、重新扫，拿到新的句柄。全局知识库也可以关，接口不拦。`-32001` 句柄不存在。

### `documents.list` — 列全部文档

**请求参数**：`{ "workspace": "s1" }`

**返回体**

```json
{
  "documents": [ { "doc_id": "…", "title": "工具系统笔记", "folder": "资料/读书", "path": "资料/读书/工具系统笔记.wemd" } ],
  "folders": [ { "path": "资料" }, { "path": "资料/读书" }, { "path": "空的" } ]
}
```

按路径排。`folders` 列工作空间里的全部文件夹，递归，含空目录，跳过 `.wem` 和以点开头的目录；`path` 用正斜杠分隔，和文档的 `path` 同一口径。

### `documents.get` — 打开一篇文档

**请求参数**：`{ "doc_id": "…" }` · **返回体**：`DocumentSnapshot`

### `documents.create` — 新建文档

**请求参数**：`{ "title": "标题", "folder": "资料" }`（`folder` 可选，不给就是根）

**返回体**：新建文档的 `DocumentSnapshot`。文档的 ID 由 daemon 生成，形如 `20261123120000-k3v9q2m`。

**错误**：`-32602` 文件夹不能用，比如往上走、绝对路径、以点开头。

### `documents.rename` — 改标题，或者换文件夹

**请求参数**：`{ "doc_id": "…", "title": "新标题", "version": "…", "folder": "资料" }`（`version` 可省：给了就核对，旧了回 `-32002`；`folder` 可省：不给就留在原文件夹，空串是根，给了就把文档移到这个已经存在的文件夹） · **返回体**：`DocumentSnapshot`

文件名跟着标题走。文档的 ID 不变，指向它的引用不断。换文件夹时文件名按标题定、只换目录；目标位置已经有别的文档就拒绝，不自动加序号（`(2)` 的规则只属于 `documents.create`）。

**错误**：`-32001` 目标文件夹不存在；`-32002` `version` 对不上，文件不动；`-32602` `folder` 不合法，或者目标文件夹里已经有同名的文档（此时源文件不动）。

### `documents.open_file` — 打开一篇不在知识库里的文档

**请求参数**：`{ "path": "D:\\草稿.wemd" }`，一个 `.wemd` 文件的路径。不在任何知识库里也行。

**返回体**：`DocumentSnapshot`。按路径直接读包，不查索引。

**错误**：`-32001` 路径上不是一篇文档（文件不在，或者不是一个文件）；`-32602` 路径在某个打开着的知识库里（那篇走 `documents.get` / `blocks.*`）；`-32603` 包打不开（含超过条目大小上限的包）。

### `documents.save_file` — 保存一篇不在知识库里的文档

**请求参数**：`{ "path": "D:\\草稿.wemd", "document": DocTreeView, "version": "…" }`（`version` 必带：单文件没有知识库的锁和索引，版本核对是唯一挡住静默覆盖的关口）

**返回体**：存完之后的 `DocumentSnapshot`。整棵树先过规则，再写回原文件，文件名不动。

**错误**：`-32001` 路径上不是一篇文档；`-32002` 文件在读过之后被别处改过（`version` 对不上），文件不动；`-32602` 少了 `version`、路径在某个打开着的知识库里、树不合规则，或者根不是文档。

### `folders.create` — 新建文件夹

**请求参数**：`{ "workspace": "s1", "path": "资料/读书" }`（相对工作空间根的路径，可以多级，反斜杠当分隔符）

**返回体**：`{}`。在工作空间根下建出这个目录，父目录不在就一起建出来。

**错误**：`-32001` 句柄不对；`-32602` 路径不合法（空串、`.` 或 `..` 段、以点开头的段、绝对路径或越出工作空间）、这个文件夹已经存在、目标是工作空间根或 `.wem`；`-32603` 目录建不出来。

### `folders.delete` — 删除文件夹

只删空文件夹：里面没有文件、也没有子目录；以点开头的文件也算内容。

**请求参数**：`{ "workspace": "s1", "path": "资料/读书" }`

**返回体**：`{}`。

**错误**：`-32001` 句柄不对，或者这个文件夹不存在；`-32602` 文件夹不是空的（报错点名里面有几篇文档、几个文件、几个子文件夹）、目标是工作空间根或 `.wem`、路径不合法；`-32603` 文件夹删不掉（读目录或删除失败）。

### `blocks.insert` — 插入一个块

连同它的子树一起插进去。

**请求参数**

```json
{
  "doc_id": "…",
  "block": { "id": "…", "type": "paragraph", "content": "正文" },
  "at": { "parent": null, "after": "b0", "before": null }
}
// at 可选，不给就是文档根的末尾
```

**返回体**：`DocumentSnapshot`
**错误**：`-32602` 锚点不是那个父块的孩子、块的类型不认识、ID 和文档里已有的块重复、这种类型的块不能装子块。

### `blocks.insert_many` — 一次插入一批块

整批按数组顺序紧接着排在同一个位置，一次校验、一次存盘、一次重建索引；要么整批都进去，要么什么都不写。

**请求参数**

```json
{
  "doc_id": "…",
  "blocks": [
    { "id": "p1", "type": "paragraph", "content": "一" },
    { "id": "p2", "type": "paragraph", "content": "二" }
  ],
  "at": { "parent": null, "after": "b0", "before": null }
}
// at 可选，整批都放在这一个位置；不给就是文档根的末尾
```

**返回体**：`DocumentSnapshot`

**错误**：`-32602` `blocks` 是空数组，或者其中一块不合法（锚点不对、ID 和文档里已有的块或同批别的块重复、类型不认识、这种类型的块不能装子块）；`-32002` `version` 对不上，文件不动；`-32603` 某一块的 ID 已经被别的文档占了，报错点名两篇文档和那个块 ID，文件已经存下、索引保留旧行。

### `blocks.update` — 改一个块

类型、正文、引用、属性可以一起改。没给的不动。

**请求参数**

```json
{
  "doc_id": "…", "block_id": "b1",
  "change": {
    "block_type": "heading",
    "content": "标题",
    "set_props": { "level": 2 },
    "remove_props": ["language"]
  }
}
```

`content` 和 `reference` 有三种情况：键不出现是不动，给字符串是设成它，给 `null` 是清掉。

**返回体**：`DocumentSnapshot`

### `blocks.move` — 移动一个块

连同子树一起挪。

**请求参数**：`{ "doc_id": "…", "block_id": "b1", "to": { "parent": "l1", "after": "i0" } }`

**返回体**：`DocumentSnapshot`
**错误**：`-32602` 把块放到了自己或自己的子块下面。

### `blocks.delete` — 删除一个块

**请求参数**：`{ "doc_id": "…", "block_id": "b1" }` · **返回体**：`DocumentSnapshot`

### `blocks.search` — 全文搜索

**请求参数**

```json
{ "query": "关键词", "doc_id": "…", "limit": 50 }
// doc_id 可选：只搜这一篇；limit 可选，缺省 50，最多 200
```

**返回体**

```json
{ "hits": [ { "doc_id": "…", "block_id": "b1", "body": "命中的那一段正文" } ] }
```

### `blocks.lookup` — 按块 ID 取块

**请求参数**：`{ "workspace": "s1", "block_ids": ["b1", "b2"] }`

**返回体**：`{ "blocks": [ … ] }`，和 `block_ids` 一一对应、同序。每项是一个块在哪篇文档里，和块本身连子块：`{ "block_id": "b1", "doc_id": "…", "doc_title": "…", "block": BlockNodeView }`；找不到的块 `doc_id`、`doc_title`、`block` 都是 `null`。

**错误**：`-32001` 句柄不对。

### `blocks.to_markdown` — 块写成 Markdown

复制、导出走这里。块和文字的换算只有内核一份，界面不自己写。

**请求参数**：`{ "blocks": [ … ] }`，几个块连子块，形状同 `BlockNodeView`。不碰文档，所以不带 `workspace`。

**返回体**：`{ "markdown": "## 标题\n\n- 一\n" }`，块之间空一行。

### `blocks.from_markdown` — Markdown 写成块

粘贴、导入走这里。

**请求参数**：`{ "markdown": "## 标题\n\n- 一\n" }`

**返回体**：`{ "blocks": [ … ] }`，块序列连子块，ID 都是新的，调用方要沿用就自己再生成。
**错误**：`-32602` 解析出来的树不合规则（比如列表里出现了段落）。

### `assets.put` — 资源放进文档的包

**请求参数**：`{ "workspace": "s1", "doc_id": "…", "data": "iVBORw0KGgo…", "mime": "image/png", "version": "…" }`（`mime` 可省，扩展名从内容的前几个字节认；`version` 可省，给了就核对，旧了回 `-32002`）。`data` 是资源的字节按 base64 写成的字符串。

**返回体**：`{ "snapshot": DocumentSnapshot, "asset_id": "…" }`。资源不进正文，快照的版本号和放进之前一样；`asset_id` 是内容的哈希（32 个小写十六进制字符），图片、音频、视频、文件块的 `ref` 填它，同一份内容放几次都是同一个 ID。

**错误**：`-32001` 句柄或文档不对；`-32002` `version` 对不上，文件不动；`-32602` `data` 解不开 base64；`-32603` 包写不进去或索引出错。

---

## 文件树 — `fs.*`

桌面端工作台的文件树与代码预览走这一组：列目录、读文件、按版本写，以及新建、改名 / 移动、删除。文件树是文件夹的属性，不需要先有会话。读数与写操作共用一条路径边界和同一个权限引擎：读视图过 `read_file` 规则、写操作过 `write_file` 规则（与 `/file`、`write_file` 工具同一道门）；没有审批窗口，`Ask` 与 `Deny` 一样按拒绝处理。线上形状以生成的 `DirectoryListingView`、`FileContentView`、`FileWriteOutcome`、`FsPathView`、`FsChangeNotification` 为准。

**路径与允许范围**：`path` / `new_path` 一律绝对路径。`folder` 是允许范围（打开着的文件夹，绝对路径）：给了就要求每条触及的路径词法折叠后、以及 `canonicalize` 展开父目录后都落在 `folder` 之内（符号链接指到外面也拒），`folder` 自己不能当操作目标。`fs.list` / `fs.read` / `fs.write` 的 `folder` 必填；`fs.create` / `fs.rename` / `fs.delete` 的 `folder` 可省：省了就按绝对路径处理，权限引擎取路径自己的父目录（与 `GET /file` 同一条，该目录的 `.wem/permissions.json` 照常生效）。路径只展开**父目录**、文件名原样拼回去——不改写叶子上的符号链接。

### `fs.list` / `fs.read` / `fs.write` — 读视图与按版本写

- `fs.list { "folder", "path", "offset"?, "limit"? }` → `DirectoryListingView`：列一层目录，`path` 为空串是 folder 本身；一页最多 500 条（`has_more` 表示后面还有），顺序按名字稳定（大小写归一再按原名破平），翻页不重不漏。
- `fs.read { "folder", "path" }` → `FileContentView`：`version` 是完整字节的 blake3 十六进制串（编辑器的 `baseVersion`，截断也按整份算）；一次最多 256 KB、4000 行，超限 `truncated`；二进制只给 `is_binary` 标记，正文空串。
- `fs.write { "folder", "path", "content", "expected_version" }` → `FileWriteOutcome`：`expected_version = null` 只许新建，给了就必须等于磁盘当前版本；写成与版本冲突都走正常返回（冲突带磁盘现状 `conflict`，不是错误码），原子写盘（同目录临时文件 + rename）。错误只留给越界、权限与 IO 失败。

### `fs.create` — 新建文件或文件夹

**请求参数**

```json
{
  "path": "L:/proj/src/new.txt",   // string，必填：绝对路径
  "kind": "file",                   // "file" | "folder"，必填
  "folder": "L:/proj"               // string，可选：允许范围（不在范围内或展开后跑出去都拒）
}
```

**返回体**

```json
{ "path": "L:/proj/src/new.txt" }   // 规范化后的绝对路径（FsPathView）
```

- `kind = "file"`：建一个**空文件**（`create_new`，不覆盖）；目标已存在（文件、目录或符号链接）→ `-32602`「已经存在」。
- `kind = "folder"`：**只建一层**（不 `create_dir_all`）；父目录不存在 → `-32001` 点名父目录；目标已存在 → `-32602`「已经存在」。
- 成功向所有连接广播 `fs.changed`（`kind: "created"`）。

### `fs.rename` — 移动或改名

**请求参数**

```json
{
  "path": "L:/proj/src/a.rs",       // string，必填：绝对路径，源（文件或文件夹）
  "new_path": "L:/proj/lib/b.rs",   // string，必填：绝对路径，新位置；可在别的目录
  "folder": "L:/proj"               // string，可选：允许范围，两条路径都要在范围内
}
```

**返回体**

```json
{ "path": "L:/proj/lib/b.rs" }      // 新位置（规范化后的绝对路径）
```

- 文件或文件夹都可（文件夹整棵树跟着走）；跨目录、跨盘都行。
- 目标是已存在的文件、目录或符号链接 → `-32602`「目标已经存在」，**绝不覆盖**，源留在原处。
- `new_path` 跑出 `folder` 允许范围（或展开父目录后跑出去）→ `-32602`（消息以「路径不可写：」开头），两边都不动。
- 同盘直接 `rename` 原子落位；跨盘先拷进目标目录里的临时文件，`persist_noclobber` 落位（存在就拒）再删源；删源失败回滚已落位的目标，错误文案写明两处状态。
- 不能把文件夹移进它自己里面（`-32602` 点名）。成功向所有连接广播 `fs.changed`（`kind: "renamed"`，带 `old_path`）。

### `fs.delete` — 送进系统回收站

**请求参数**

```json
{ "path": "L:/proj/lib/b.rs", "folder": "L:/proj" }   // folder 可选，同 fs.rename
```

**返回体**：`{}`

- 把文件或文件夹（递归整棵树）送进**系统回收站**（`trash` crate：Windows 回收站、macOS 废纸篓、freedesktop trash），不硬删。回收站给不出的环境（如 CI 容器、没有桌面会话的 Linux）退回直接删除并在日志里记一条 warn——两种情况下原路径都不留在原处。
- 根目录 / 盘符根、用户主目录、`folder` 根自己 → `-32602` 点名拒绝。防的是误操作把整块盘或整个家目录送进回收站（Windows 回收站本来就拒收根目录；退回直接删除时会毁掉整机数据）。
- 回收站不可用且直接删除也失败 → `-32603`，文案写明两边各报了什么。
- 成功向所有连接广播 `fs.changed`（`kind: "deleted"`）。

**错误码（三个写操作）**

| 情形 | 码 |
| --- | --- |
| 参数不合法（非绝对路径、`kind` 非法、动根目录 / 主目录 / 文件夹根） | `-32602` |
| 撞名（`fs.create` 目标已存在 / `fs.rename` 目标已存在） | `-32602` |
| 越界（路径或展开后的父目录在 `folder` 之外）与权限门 `Ask` / `Deny` | `-32602`（消息以「路径不可写：」开头） |
| 父目录缺失、`fs.rename` 源不在、`fs.delete` 目标不在 | `-32001`（父目录缺失点名父目录） |
| 回收站不可用且直接删除也失败 | `-32603` |

**变更事件 `fs.changed`**：三个写操作成功后向**所有已连接客户端**广播（与 `document.changed` 同一订阅模型，不需要先订阅）。`params` 是 `FsChangeNotification`：`{ "path": "L:/proj/lib/b.rs", "kind": "created" | "renamed" | "deleted", "old_path"?: "L:/proj/src/a.rs" }`；`old_path` 只在 `renamed` 时出现。daemon **不监听磁盘**：只报经 `fs.create` / `fs.rename` / `fs.delete` 做的改动，外部程序改的由客户端刷新树时自己发现。

---

## 设置 / 语音 — `settings.*` / `audio.*`

这两组和会话、agent 都无关：`settings.*` 管用户设置的读写，`audio.*` 管语音这块（看后端状态、把录音转成文字、读写语音配置）。

### `settings.get` — 读用户设置

**请求参数**：`{}` · **返回体**：= `settings.json` 的整个内容（任意 JSON 对象；后端不管结构，前端自己校验）

### `settings.set` — 写用户设置

整体写入（原子写，先写临时文件再改名，不会出现半个文件）。

**请求参数**：`{ "settings": { /* 任意 JSON 对象 */ } }` · **返回体**：`{ "ok": true }`

### `audio.status` — 语音后端状态

看当前用哪个后端、本地模型是否就绪。

**请求参数**：`{}`
**返回体**

```json
{ "active": { "id": "whisper", "wire": "openai" }, "local_ready": false, "local_model": "sense-voice" }
// active 为 null = 没有可用后端
```

### `audio.config.read` — 读语音配置

和 `agent.config.*` 是同一套打码语义（api_key 打码）。

**请求参数**：`{}` · **返回体**：`{ "audio": { /* providers / default */ } }`

### `audio.config.write` — 写语音配置

只覆盖 `providers` 和 `default` 两个字段。

**请求参数**：`{ "audio": { "providers": [ … ], "default": "whisper" } }`
**返回体**：`{ "ok": true, "provider_count": 1, "active": "whisper" }`

---

## 其它

剩下两个不归类的方法：问版本、采集工作区信息。

### `server.info` — 版本信息

**请求参数**：`{}` · **返回体**：`{ "version": "abc1234", "protocol_version": 3 }`

### `folder.info` — 工作区信息

文件夹名 + 当前分支 + 未提交变更数（客户端展示用；git 采集在内核做，客户端不自己跑 git）。

**请求参数**：`{ "dir": "/path/to/project" }` · **返回体**：`{ "name": "wem", "git_branch": "main", "git_dirty": 3 }`

---

## 通知 — daemon 主动推给客户端

前面都是客户端主动问、daemon 答。还有一条反过来的路：daemon 主动把消息推给客户端。通知**没有 `id`**，单向，客户端收到处理即可，不用回。它的信封是 `{ "jsonrpc":"2.0", "method":"<通知名>", "params":{…} }`。

| 通知                                        | `params`                                                    | 客户端拿它做什么                                                                          |
| ------------------------------------------- | ------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| `agent.event`                             | `{ "session_id":"s1", "agent_id":"helper", "epoch":"…", "seq":43, "event": {…} }` | 已订阅 Agent 的过程流：正文流、工具进度、状态、审批/提问请求。序号不连续时重取快照 |
| `agent.error`                             | `{ "session_id":"s1", "error":"…" }`                       | 会话级错误（比如 chat 启动失败）。**必须消费**，否则客户端会一直等下去              |
| `session.metadata`                        | `{ "session_id":"s1", "roster": {…}, "queued_inputs": [] }` | Session 元数据；收到就整体替换本地快照                                              |
| `document.changed` | `{ "workspace":"s1", "doc_id":"doc-1" }` | 一个工作空间里的一篇文档变了：新建、改标题、换文件夹、改内容。列表刷新，开着它的界面重新拉这一篇 |
| `document.deleted` | `{ "workspace":"s1", "doc_id":"doc-1" }` | 一个工作空间里的一篇文档被删了 |
| `fs.changed` | `{ "path":"L:/proj/lib/b.rs", "kind":"created"\|"renamed"\|"deleted", "old_path"?:"L:/proj/src/a.rs" }` | 文件树变了：只报经 `fs.create` / `fs.rename` / `fs.delete` 做的改动，广播给所有连接；外部改动不推送 |


### `agent.event` 里的 `event`

`event` 是一个 `AgentEvent`（用 `type` 字段区分种类，序列化后是小写下划线名）。一次回复里，你会按顺序收到大致这些：

```json
{ "type": "thinking_delta", "text": "…" }     // 思考增量（模型在「想」）
{ "type": "text_delta", "text": "…" }          // 正文增量，模型在逐字说，界面拼接
{ "type": "tool_call_begin", "id": "…", "name": "read_file", … }   // 要调工具了
{ "type": "permission_required", "approval_id": "…", "tool_name": "…", … } // 等审批；回执必须带同一 id
{ "type": "tool_call_end",   "id": "…", … }    // 工具调完了
{ "type": "phase_changed", "phase": "preparing_step" }   // 阶段变化（准备中 / 执行工具 / 取消中 / …）；取消请求到达时 daemon 会补报一条 cancelling（循环正在收尾），结局由随后的 run_settled 交代
{ "type": "retry", "attempt": 2, "max_attempts": 5, "delay_ms": 4000, "reason": "API error (status 503): …" }    // 模型调用失败，循环在退避重试：第 2 次重试（上限 5），等 4000 毫秒后再发
{ "type": "context_changed", "generation": 7, "used": { "total": 9300, "system": 2100, "environment": 400, "tools": 2700, "summary": 0, "messages": 4100 }, "budget_tokens": 200000, "compact": "idle" }    // 每步组装后：上下文变了，带占用的分类、预算与压缩状态，状态栏的 ctx% 直接用它
{ "type": "run_settled", "outcome": "completed" } // 这一轮彻底结束，界面这时恢复可输入
```

`usage_reported` 是服务商对刚完成那次模型调用上报的用量，每步至多一条，在 `context_changed` 之后、`run_settled` 之前到：`report` 是这次请求的输入、输出与缓存命中、新建，统计、校准、tok/s 与成本都从它取，上下文占用不在里面。服务商没给用量时这条事件不发：「没有」不写成 0。`model` 与 `endpoint` 是这一轮**实际**用的模型与端点（走路由换了一家之后 `endpoint` 报的是真正服务的那一家），界面按它们显示，不按配置猜。

`context_changed` 每步组装后发一条（换模型、手动压缩、清空、回退之后也发），带报告的代数、占用的分类（`total` 是校准后的数，五个分类是本地估算的分账）、这一步的硬上限与后台压缩状态。内核只发代数，这些小数字由 daemon 收到信号后查一次报告补上；状态栏的 ctx% 与压缩标记直接用它，不必再查。面板想画分段与警告时经 `agent.context` 取完整报告；分段不随事件推，每步几百段太重。

`retry` 只在模型调用失败、循环决定重试时出现（重试几次、怎么退避由模型层的 `RetryPolicy` 定）。`attempt` 从 1 数起，`max_attempts` 是重试上限，`delay_ms` 是这次实际要等的时长（已含 `Retry-After` 与抖动），`reason` 是错误的一句话摘要（原文的首个非空行，超过一百字符截断）。客户端要把它当成「在重试」显示出来，而不是显得卡死。等待期间同一条事件流上还可能夹着 `input_queued` / `input_claimed` 这类队列记账事件——它们不是重试的结果，不结束这条提示；说明结果的是成功后的增量、下一个 `retry`、或最终的 `error`。

完整变体与字段以 `wem-protocol/src/wire/agent/event.rs` 为准。**关键的一点**：客户端遇到没见过的 `type` 不要报错。TUI 的读循环按 `AgentStreamEvent` 解析整条通知，解析失败就整条丢掉，界面不会崩，代价是这条事件看不见。新增事件因此不会让老客户端出错，只是老客户端看不到它。

### 一个容易混的地方：两个「结束」

`run_settled` 和 `loop_end` 是两个层级的结束信号：

- `loop_end`：**每做完一个工具批次**（模型一次要求的若干个工具调用）就发一次。后面可能还有：自动压缩会触发续跑、排队的消息会让它继续转。所以它只说明这一批工具跑完了。
- `run_settled`：**真的、彻底结束了**，不会再有重试、压缩、续跑。界面要恢复成「可以输入」的状态，看的是这个。

### 为什么有的走应答、有的走通知

一问一答、客户端主动发起的那些（发消息、回答问题），用请求/应答；不好预测什么时候发生的那些（模型在吐字、别的客户端改了文档），用通知推。
