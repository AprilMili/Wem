# 配置：wem.json 怎么读、怎么改、怎么生效

Wem 的配置是一份 `wem.json`（另有与它无关的两份文件，见文末）。它是 daemon 的资产：只有 daemon 读它、写它；三个客户端都不直接碰文件，改配置走界面（背后是 RPC）。

## 文件在哪

查找链从高到低：

1. `WEM_CONFIG` 环境变量：设了就用它；
2. 开发模式：数据根下的 `wem.json`；
3. 生产模式：当前目录下的 `wem.json` 存在就用它，否则用数据根下的。

数据根的位置：`WEM_DATA_ROOT` 设了就用它。否则开发模式取仓库根下的 `.wem_develop/`（仓库根是从可执行文件向上找到的含 `.git` 的目录，找不到就退回启动目录），生产模式取用户主目录下的 `.wem/`。开发与生产的判定在 `wem-layout/src/paths.rs` 的 `is_dev`：`WEM_ENV` 显式指定优先，没设时按编译类型，debug 编译算开发。

测试进程不走这条链：每个测试二进制在碰数据根之前把 `WEM_DATA_ROOT` 指到自己那份临时目录（系统临时目录下以 `wem-test-` 开头），跑测试不碰开发者的 `.wem_develop/`。同一处还把 `USERPROFILE` / `HOME` 指到这份临时目录——`WEM_DATA_ROOT` 管不到家目录，全局助手的工作区（`~/.wem/workspace`）与全局权限配置直接读它，不一起搬就会写进用户家里。那份临时目录进程退出后不删（静态量不跑析构），前缀就是给它留的记号。

读进来之后还会套一层环境变量覆盖（`config/file.rs` 的 `apply_env_overrides`）：`WEM_DB_PATH`、`WEM_DEFAULT_MODEL`。所以值的优先级是**环境变量 > 文件 > 代码默认**。daemon 的监听地址不来自配置文件：它走命令行（`wem daemon --host/--port`），客户端连哪个端口走 `WEM_PORT` 或按构建模式的默认。

两个要知道的边界：

- **文件缺失或写坏时 daemon 照旧启动，但没有模型可用。** 文件不存在时启动会写一份空模板（`{"agent":{"endpoints":[]}}`），解析失败则只记一条 warn；两条路都回落到全默认值。默认配置里 `endpoints` 是空的，`init.rs` 的启动装配只记一条 warn、以空的 `Catalog` 启动（没有内置端点表，模型端点必须写在配置里或经设置界面加上）；真去调模型时才会拿到「未配置 [agent].endpoints」的错误。
- 相对路径（如 `database.path`）按 daemon 的启动目录解析。

## 文件长什么样

顶层三段，全部可省：缺的字段用默认值，不认识的键静默忽略（所以可以在文件里用 `_comment` 之类的键写说明文字）。

| 段 | 内容 |
|---|---|
| `database` | `path`——数据库文件位置，默认数据根下的 `wem.db`。启动时打开一次，**改了要重启**。 |
| `agent` | 主体：模型与路由、工具、hooks、MCP、上下文管理器的配置（逐字段见下） |
| `audio` | 语音识别：`default`（用哪个 provider）+ `providers` 列表（`id` / `name` / `wire`（`openai` 或 `local`）/ `base_url` / `api_key` / `env_key` / `model`）。生效规则：`default` 指定且存在就用它，否则本地 provider 兜底，再否则第一个 |

### agent 段字段表

| 字段 | 含义 | 默认 | 改完怎么生效 |
|---|---|---|---|
| `model` | 默认走哪一路：`"<端点或路由>/<模型>"`（`<端点>` 位可以写端点 id 或 `[routes.<名字>]` 里的路由名）。没写则用第一条已注册模型 | 空 | 热重载，下一步生效 |
| `max_tokens` | 输出上限的全局默认（端点同名字段可覆盖） | 16384 | 热重载 |
| `temperature` | 采样温度的全局默认。三层取第一个有值的：端点写死的、会话创建时显式给的、这里 | 0.3 | 热重载 |
| `endpoints` | 端点列表（见下一节）。**空 = 没有可用模型**：daemon 照常启动，只是没有模型可调；界面保存空列表会被拒 | 空 | 热重载 |
| `routes` | 具名路由：`[routes.auto] = { "endpoints": ["deepseek", "openai"] }`（数组顺序 = 试的顺序，一家失败换下一家） | 空 | 热重载 |
| `compaction` | 压缩这一路：`compaction.model` 与 `model` 同一种写法（含裸模型名）；写错与 `model` 同一档，注册当场报 `[agent].compaction.model = "…" 无效：…`；缺省或空串才是沿用会话模型 | 空 | 热重载 |
| `thinking` | 思考档位的全局默认（四档之一）；不写就是 `medium`。四层与夹取规则在 [端点与选择](../08-agent-service/03-model-endpoints/01-endpoints-and-selection.md) | `medium` | 热重载，下一步生效 |
| `thinking_budget` | 思考预算 token 的全局默认（Anthropic 协议用；端点同名覆盖）。不写按档位取默认表，见 [模型这一层](../03-agent-core/02-model/01-模型这一层.md) | 按档位 | 热重载 |
| `custom_headers` | 全局静态 HTTP 头；端点的 headers 先占位，同名时全局只补缺、不覆盖 | 空 | 热重载 |
| `hooks` | 生命周期钩子（`event` / `command` / `matcher`） | 空 | 热重载（整个引擎替换） |
| `max_sub_agents` | 子 agent 池上限 | 10 | 热重载 |
| `idle_timeout_secs` | 空闲多久释放内存（秒）：子 agent 空闲休眠与会话闲置卸载共用 | 300 | 热重载 |
| `shell` | shell 可执行文件（支持 powershell / pwsh / cmd / bash / sh） | 无（Windows 用 powershell、Unix 用 sh） | **要重启** |
| `mcp_servers` | MCP 服务器列表（stdio：`name` + `command`/`args`/`env`；HTTP：`name` + `url` + `headers`，逐字段见下） | 空 | 热重载，但连接在后台对齐（新加的连上，删掉的断开，配置变了的按新配置重连）；保存不等连接完成 |

| `budget_tokens` | 单次 Run 的 input+output 累计硬上限；不控制上下文窗口。新建会话的默认值，会话创建时显式给的优先 | 无（不限） | 热重载，新建的会话即用新值 |
| `context_limits` | 主/子 Agent 各自可用的上下文额度；装配时业务按角色取其中一个数交给内核，内核再与模型窗口取较小值 | 无（跟随模型窗口） | 热重载，新装配的 agent 生效（已在内存的沿用装配时那一个数） |
| `context` | 上下文管理器的配置：`compact_threshold`（压缩线，允许 0.5–0.95）、`compact_keep_tail`、`compact_max_retries`、`include_environment`（环境层开关）。每个 agent 的上下文管理器出生时拿一份 | 代码默认 | 热重载，经内核的 reconfigure 推到每个会话的每个成员（在途的压缩结果是按旧线压的，作废） |
| `tool_schema_budget` | 工具声明的软预算（token；0 = 不限）：可选来源超限时整组推迟。出生时记进 agent 的档案，每步解析工具表按它 | 16384 | 热重载，新装配的 agent 生效（已在内存的沿用出生时那一个数） |
| `harness` | harness 配置表（名字 → 一套装配预设，见下） | 空 | 热重载（下次按名读它时用新表） |


主、子 Agent 的额度分开写：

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

省略或写 `0` 表示跟随模型声明的 `ctx`。配置值大于模型窗口时，以模型窗口为准。

上下文管理器的配置单独一段；harness 预设里不再有 `compact_threshold`：

```json
{
  "agent": {
    "context": {
      "compact_threshold": 0.85,
      "compact_keep_tail": 4,
      "compact_max_retries": 2,
      "include_environment": true
    },
    "tool_schema_budget": 16384
  }
}
```

### harness 配置

`agent.harness` 是名字到一套**装配预设**的映射：`spawn_agent(harness: "reviewer")` 按名读它，装出那个子 agent。字段全可缺省，缺省 = 沿用主 agent 那份：

| 字段 | 含义 |
|---|---|
| `model` | 用哪个模型（必须是已注册的；写模型 id 或 `<端点 id>/<模型>` 都认） |
| `thinking` | 思考档（`off` / `low` / `medium` / `high`）。不参与「只能更紧」：模型不支持的档照常夹到最近的可用档，夹过的事实进名册与自检 |
| `tools` | 工具名单（必须落在主 agent 可用范围之内，且子 agent 拿得到；别名也认，归一在派发那一刻做） |
| `prompt` | 角色说明，接在子 agent 身份段之后进 system |
| `budget_tokens` | 单次 Run 的 token 预算（不能超过主 agent 的） |

启动、写盘、热重载三处都过校验，越界与未知名当场拒，报错点名「哪个配置、哪个字段、允许范围」（`thinking` 是闭合枚举，非法值在解文件那一步就拒）；`[agent].context.compact_threshold` 的范围校验（0.5–0.95）跟着键走，同样在这三处拒。越权的组合（工具超出主 agent、预算比主宽、模型未注册）在派发那一刻拒，不静默夹掉。预设经 `harness::apply` 一处落到子 agent 的会话级设置（`model`、`thinking`）与出生事实（`tools`、`budget_tokens`、`prompt` 接在身份段后）上。设计与为什么这么切见 [可装配 harness](../03-agent-core/01-agent-core与可装配harness/01-agent%20core%20与可装配%20harness.md)。

### endpoints 列表

每一项是一个端点。必填四个：`id`（标识，配置引用与切换按它匹配）、`name`（显示名）、`base_url`、`protocol`（模型接口方言：`chat` / `responses` / `anthropic_messages`）。可选：

| 字段 | 含义 |
|---|---|
| `api_key` / `env_key` | key 的两种给法：明文直接写；或写存 key 的环境变量名。读取顺序：明文 > 环境变量 > 都没有（本地无鉴权端点，如 ollama、vLLM）。两个都不给是合法配置 |
| `models` | 该端点可用的模型列表 |
| `thinking` | 这个端点的模型默认用哪一档思考；不写 = 跟随 `[agent].thinking` |
| `thinking_budget` | 覆盖 agent 段的思考预算 |
| `max_tokens` / `temperature` | 局域请求默认，覆盖全局 |
| `http_headers` / `env_http_headers` | 额外 HTTP 头；后者写「header 名 → 环境变量名」，值运行时读，敏感头不进配置文件。值里可以写 `${session_id}`，发请求时换成这一轮的会话标识（主 agent 是 `main-<会话 id>`，子 agent 是它的 id，与前缀缓存的 `prompt_cache_key` 同一个值）；拿不到这个标识时，带占位的那一条头整条不发。头名不参与替换，也没有别的占位。其中带 `Authorization` 时视为用户接管鉴权，daemon 不再自动加 `Bearer` |
| `allow_empty_signature` | Anthropic 系思考回传的兼容开关（默认 false）：无签名的思考块投影成普通文本块；置 true 则按空签名形态回传——给接受空签名的兼容端点用（对齐 Pi 的 `compat.allowEmptySignature`） |

**客户端身份**：发往模型的请求统一带 `User-Agent: wem/<版本>`——网关按 UA 认客户端，HTTP 库的默认库名会被当成通用 SDK。

**models 的写法**：每项是 `{ "id": "...", "thinking": "medium", "capabilities": { "context_window": 200000, "max_output": 8192, "input": { "text": true, "image": false }, "thinking_levels": ["low", "medium", "high"], "cost": { ... }, "tool_updates": "none" } }`。`input.image` = 能看图（没声明的模型收到图片会降级成文字占位）。能力为什么必填、`thinking_levels` 与条目 `thinking` 的含义和校验，都在 [端点与选择](../08-agent-service/03-model-endpoints/01-endpoints-and-selection.md)；模型名可以带展示标注（如 `[1M]`），请求前会被剥掉。表单里的「从服务商拉取」只回模型名候选，**不能当能力来源**，保存前要补齐能力。

能力里还有一项 `tool_updates`：取值 `none` / `addition_only`，不写就是 `none`，说这个模型怎么接工具表变化（见 [三家的报文](../03-agent-core/02-model/02-三家的报文.md)）。只有 `responses` 协议的端点能写 `addition_only`；别的协议这么写，注册时报错点名模型、端点与协议，不静默当 `none` 用。

**两级怎么合流**：局域（端点条目）优先，全局（agent 段）兜底，都没有用代码默认；headers 是特例：局域先占位，全局只补缺。合流在装配时做，见下文「装配链」。思考档位不是这两层，见上表 `thinking` 那一行。

### 模型与路由的选择串

`[agent].model` 与 `[agent].compaction.model` 有哪几种写法、怎么解析、报什么错，规则在 [端点与选择](../08-agent-service/03-model-endpoints/01-endpoints-and-selection.md)（那一篇也有完整的示例）。这里只记配置文件自己的几条约束：路由名不能与端点 id 同名（撞了的话选择串只会认路由，那个端点就选不到），也不能含 `/`；`[routes.<名字>].endpoints` 至少列一个、列的都得是已配置的端点 id。这几条与选择本身的校验都在注册时查：启动装配、写盘、热重载三处同一个入口，不拖到第一轮。写盘被拒时报错带 `[agent].model = "…" 无效：…` 前缀并点名具体是谁。

客户端读到的模型清单（`agent.model.list`）与切模型、建会话用同一种选择串，形状见 [API 参考](../02-protocol/02-api-reference.md)；daemon 落到会话配置里的是能唯一指到那个模型的最短写法（见 [端点与选择](../08-agent-service/03-model-endpoints/01-endpoints-and-selection.md)「会话与 harness 里写哪个模型」）。

### 报错与迁移（旧键不再被接受）

`providers`（→ `endpoints`）、端点里的 `wire`（→ `protocol`）、`default_model`（→ `model`，值写 `"<端点或路由>/<模型>"`）、`provider`（→ `[routes.<名字>]` + `"model": "<路由>/<模型>"`）、`context_policy.compact_model`（→ `[agent].compaction.model`，值写 `"<端点或路由>/<模型>"`）、`context_policy`（→ `[agent].context`，压缩三数与环境层开关；`tool_schema_budget` 搬到 `[agent]` 原位，写在 `context` 里也报错）、harness 配置里的 `compact_threshold`（已删除，预设不写压缩数字；压缩线配在 `[agent].context.compact_threshold`）都在读取时直接报错，错误里点名旧键与它的新写法，例子都是能照抄的写法。

思考那一组的旧键（`thinking_enabled` / `reasoning_effort`，以及模型能力里的 `reasoning`）怎么换、打到哪一层，见 [端点与选择](../08-agent-service/03-model-endpoints/01-endpoints-and-selection.md)。

### mcp_servers 列表

每一项是一个外部 MCP server，两种形态：`url` 有值就走 HTTP（Streamable HTTP，此时忽略 `command`/`args`/`env`），否则 spawn 子进程跑 `command`。

| 字段 | 含义 |
|---|---|
| `name` | server 名。工具名按 `mcp__{name}__{工具名}` 拼、来源标识按 `mcp:{name}` 拼，所以不能为空、不能重名、不能含 `__` 与 `:`（冒号会让 `agent.mcp.status` 的失败原因挂到别人的键上） |
| `command` / `args` / `env` | stdio 形态：命令、参数、子进程环境变量。`env` 的键名不能为空、不能含空格或 `=` |
| `url` | HTTP 形态：Streamable HTTP 端点，必须是 `http://` 或 `https://` |
| `headers` | HTTP 形态的额外请求头（托管型 server 的 `Authorization` 一类）。stdio 形态忽略 |

`env` 与 `headers` 的**值**支持 `${VAR}` 取环境变量，只在建立连接时展开：配置文件里保持占位符原文，明文 token 不必落盘，daemon 也不会把展开后的值写回去。变量没设置时这个 server 判定为连不上，原因是「缺环境变量 X」——不会静默传空串（空 token 打到远端只会得到 401，看不出是配置问题）。

密钥也可以直接把明文写在这两处。`agent.config.read` 读给配置界面时它们一律打码成 `***` 加尾四位（原文不出 daemon），表单把打码值原样写回表示「没改动」，daemon 按 server 名 + 键名找回旧真值；给新 server 或已有 server 上新写的键回传打码值会被拒（没有旧值可还原，`***` 不落盘）。

```json
{
  "agent": {
    "mcp_servers": [
      { "name": "local-repo", "command": "npx", "args": ["-y", "some-mcp-server"], "env": { "TOKEN": "${REPO_TOKEN}" } },
      { "name": "hosted", "url": "https://mcp.example.com/mcp", "headers": { "Authorization": "Bearer ${MCP_TOKEN}" } }
    ]
  }
}
```

内核里没有内置联网能力：联网一律由这里配的 MCP server 提供，抓网页（`web-reader`）、搜网页（`web-search-prime`）一类装上就有。可选来源要先用 `source_set_enabled` 启用，才进下一步的工具声明面。

## 怎么改：两条路

### 直接编辑文件

daemon 常驻监听配置文件所在目录，按文件名过滤（编辑器「写临时文件再改名」的原子保存靠这个才看得见），事件到齐后 300ms 防抖合并成一次重载。保存即生效，不用重启，除非改的是上表标「要重启」的字段。

**删除文件不触发重载**（监听只认修改与创建）；重载失败不打扰：解析不过或装配失败都保留旧配置、记一条 warn，等下一次保存再试。

### 配置界面

TUI 的 `/config`、桌面端的「设置 → Agent」和插件端的设置页是同一套 RPC：

- `agent.config.read` 读的是**文件当前的内容**（不是运行中的状态）：保留未知字段，密钥（`api_key` 与 MCP 的 `env` / `headers` 值）打码成 `***` 加尾四位，原文不出 daemon。表单没展示的字段（hooks、手写注释等）保存时原样保留；
- `agent.config.write` 只覆盖 `endpoints` / `model` / `max_tokens` / `mcp_servers` 四个字段。打码值原样回传 = 未修改（端点按 id、MCP 按 server 名 + 键名找回旧真值），回传空串 = 清除该 key。`mcp_servers` 先按 mcp_servers 的字段规则校验（名字空/重名/含 `__` 或 `:`、既没 `url` 也没 `command`、`url` 不是 http(s)、头名或 env 名不合法都在落盘前拒），再把打码值还原成旧真值（找不到旧值就拒），非法输入退回表单，磁盘和运行时都没动过。写盘先校验（JSON 要能解析、`endpoints` 不能为空），再临时文件 + rename 原子落盘；
- 桌面端的「设置 → MCP」编的就是 `mcp_servers` 这一节，同一个 RPC；每个 server 最近一次没连上的原因由 `agent.mcp.status` 读（键是 server 名），与 `source_get` 目录里看到的是同一份事实；
- 保存时先构建并应用、再落盘（不等 watcher 的防抖），有错当场显示在表单里；监听 300ms 后读回刚写的这份，认出它就是正在生效的那份（`config/file.rs` 的 `Applied` 记着喂出当前快照的文件原文），不再应用第二遍；
- 表单里的「从服务商拉取」调 `agent.endpoint.models`：拿表单当前填的地址与协议去探测 `GET {base_url}/models`（key 若是打码值，daemon 用已保存的真 key）。**拉取成功 = 地址和 key 都配对了**，兼作一次连接测试；拉到的模型要再保存一次才落盘。Anthropic 兼容端点的 `base_url` 有几种写法，探测按候选顺序试：`{base_url}/models`、不带 `/v1` 时再试 `{base_url}/v1/models`（智谱只认带 v1 的）、再兜底同一主机的 `{origin}/models`（OpenAI 兼容面，Bearer 认证——DeepSeek 的 `/anthropic` 路径没有列表接口，根路径有）；全部 404 时错误里点明「该地址没有模型列表接口，模型 id 按服务商文档手工填写」，不是地址或 key 配错。
- 表单里每个模型有一行「工具更新」，用 `←→` 在 `none` / `addition_only` 之间切换。读回时按 `capabilities.tool_updates` 填，保存时显式写回这个字段（没改过也写 `none`）。协议不是 `responses` 却选了 `addition_only`，表单本地就拒并指到这一行；daemon 落盘前同样拒。

## 改完怎么生效

生效的机制是两阶段提交：

1. **构建**：重读文件、解析、套环境变量覆盖，然后把 `endpoints` 合流成新的模型表（`wem-agent` 的 `agent::catalog::build_catalog`），重建 hooks；
2. **提交**：全部构建成功，才把注册表、hooks、子 agent 池参数替换进运行时共享句柄，并更新进程内的配置快照和 audio 段。

任何一步失败都保留旧态，避免出现「配置文件是新的、运行时是旧的」这种分裂。

生效时机是**下一步**：正在跑的一轮不打断，`prepare_step` 每一步都从共享句柄重新解析，所以重载完成后，下一次模型调用就用新配置。

配置界面保存走 `config::commit::edit_section`：先构建并应用，成功才落盘；落盘失败就把运行时回滚回旧配置。写盘和热重载共用同一条提交路径，语义不会各写一遍而漂移。

**MCP 对齐不在提交链上。** 换运行时成功后，新的 `mcp_servers` 只投给后台的一条对齐循环（`mcp_align` 的 `McpAligner`），保存与热重载立刻返回，不等连接握手和 `tools/list` 发现——配置里躺着几个挂死的端点，保存也不会卡住。同一时刻至多一路对齐在跑；跑的过程中又保存了一次，就等这一轮结束后用最新那份再对齐一次，中间的版本直接丢弃。

连不上的原因过后照样看得到：对齐把每个 server 的结果写进注册表的来源失败表，`agent.mcp.status` 与 `source_get` 的目录读的是同一份事实。对齐跑完才有这一轮的结果，所以保存后立刻拉可能还是上一轮的状态，等一会儿再拉一次就刷新了。

## 装配链：配置到运行时

「配置 → 能用的模型接口」之间有两段：`wem-provider` 的 `build_model_api` 只用已合流的 `EndpointConfig`（住 `wem-provider/src/endpoint_config.rs`）构造模型接口，把配置读进来、合流、装进运行时的那一段在这里。

```mermaid
flowchart TB
    f["wem.json（文本）"]
    cfg["Config 结构（settings 面的接口对象）"]
    reg["Catalog（模型名 → 本轮 ModelApi）"]
    share["放进运行时共享句柄"]
    use["每一步组装上下文前解析选择（模型名 → 端点）"]
    f -- "daemon：查找、解析、环境变量覆盖（config/file）" --> cfg
    cfg -- "wem-agent 的 catalog：合流 + 构造（build_catalog）<br/>每个端点的局域字段覆盖 agent 段全局值" --> reg
    reg --> share --> use
```

启动装配与热重载走的是同一个入口（`build_catalog`），所以「启动能用」与「改完能用」不会有两套行为。

## 另外两份文件（与 wem.json 无关）

- `settings.json`：前端自己的设置（如编辑器偏好）。daemon 只做原子读写、不校验形状，`settings.get` / `settings.set` 两个 RPC；放在数据库同目录。
- `tui-state.json`：TUI 自己的状态（主题、命令使用计数、上次会话等），客户端本地管理，不进 daemon。

## 现状里的边界

- 进程内的两次提交（表单保存与热重载）串行：`config/commit.rs` 的提交锁把「读全文 → 改段 → 应用 → 写回」整段握住，不会互相覆盖，也不会落成「运行时是新的、进程内快照是旧的」。**与手改文件之间仍是读-改-写**：手改与界面保存撞在同一刻，后写的覆盖先写的。
