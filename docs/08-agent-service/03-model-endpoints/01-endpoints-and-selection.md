# 端点与选择：接一家服务商，让 agent 用上它

接一家服务商要回答三个问题：请求发到哪、拿什么凭据、这家有哪些模型。让 agent 用上它还要再答两个：这一轮用哪个模型、写下来的模型名怎么找到那一家。这篇讲这些在 `wem.json` 里怎么写、装配时怎么变成可调用的对象。

## 端点：一家一条

`[agent].endpoints` 里一个端点一条。两个端点都接同一个模型（一家直连、一家走网关），再用一条路由把它们串起来——这是 failover 的标准写法：

```json
{
  "agent": {
    "model": "auto/gpt-4o",
    "endpoints": [
      {
        "id": "openai",
        "name": "OpenAI",
        "base_url": "https://api.openai.com/v1",
        "protocol": "responses",
        "env_key": "OPENAI_API_KEY",
        "models": [
          {
            "id": "gpt-4o",
            "capabilities": {
              "context_window": 128000,
              "max_output": 16384,
              "input": { "text": true, "image": true },
              "thinking_levels": [],
              "cost": { "input_per_million": 2.5, "output_per_million": 10.0 }
            }
          }
        ]
      },
      {
        "id": "gateway",
        "name": "Gateway",
        "base_url": "https://gw.example.com/v1",
        "protocol": "chat",
        "env_key": "GW_API_KEY",
        "models": [
          {
            "id": "gpt-4o",
            "capabilities": {
              "context_window": 128000,
              "max_output": 16384,
              "input": { "text": true, "image": false },
              "thinking_levels": [],
              "cost": {}
            }
          }
        ]
      }
    ],
    "routes": { "auto": { "endpoints": ["openai", "gateway"] } }
  }
}
```

`id`、`name`、`base_url`、`protocol` 四项必填。`id` 是端点的标识，选择串和日志都用它，不能含 `/`，也不能跟路由名同名；`protocol` 说这家讲哪种方言，取值 `chat`、`responses`、`anthropic_messages`，对应 `wem-provider` 的三个实现。配置文件这一份枚举在 `wem-protocol` 的 settings（`settings::ModelApiKind`）；模型层的那一份在 `wem-provider`（`wem_provider::{ModelApiKind, normalize_model}`），业务从它取，`normalize_model` 也用它剥展示标注。两份之间由 daemon 的 `config/translate.rs` 翻。

`models` 每项是「模型名加能力」。能力整块必填，五项一个不少：窗口、输出上限、能收什么、支持哪些思考档、价格；另有可选的第六项 `tool_updates`（不写就是 `none`）。模型名可以带 `[1M]` 这类展示标注，请求前会被剥掉，同一端点里不按标注区分模型。

## 能力为什么必填

因为窗口和输出上限没有可以猜的默认值。窗口写错，压缩和计量全按错的数算；输出上限写错，请求发不出去。所以业务在装配时校验：整块没写，按模型名报「缺能力声明」；`context_window` 或 `max_output` 是 0，报错并点名缺哪一项。

校验只在 `Catalog::from_endpoints` 这一处做，过了之后所有地方都读注册时校验过的那一份，不再从别处兜底。

思考档的声明也在这一处校验：`thinking_levels` 里不用写 `off`（关闭恒可选，写了算配置错）、同一档不能写两遍、模型条目里写的默认档 `thinking` 必须是它自己声明支持的之一。三种都在注册时按模型点名报错。

## 工具更新档：这个模型怎么接工具表变化

能力里可选的 `tool_updates` 说这个模型怎么接工具表变化：`none`（不写就是它）或 `addition_only`。两档的含义与三家协议的投影见 [三家的报文](../../03-agent-core/02-model/02-三家的报文.md)。

目前只有 `responses` 协议实现 `addition_only`。校验在 `Catalog::from_endpoints` 这一处做：非 `responses` 协议的端点声明 `addition_only` 时报错，点名模型、端点与协议，不静默当 `none` 用；TUI 配置表单本地也拦同一条。

档位是每个模型自己的声明，所以跟着模型走：`Catalog::resolve_selection` 给路由的每个候选按它自己声明的档位造模型接口，压缩那一路（`compaction_api_for`）也一样带它自己模型的档位。发请求时它经 `EndpointConfig.tool_updates` 交给 `wem-provider`。

## 凭据：明文或环境变量

`api_key` 写明文，`env_key` 写环境变量的名字，运行时读那个变量。两者都没写也合法，表示这一家不要鉴权，ollama、vLLM 这类本地服务就是这样。两者都写时，非空明文优先。

装配时它们被收成 core 的 `Credential` 枚举，明文是 `Inline`，环境变量是 `Env`。请求头同理：`http_headers` 是静态头，`env_http_headers` 写「头名到环境变量名」的映射，值运行时读，敏感值不进配置文件。头里出现 `Authorization` 就算用户接管鉴权，三家实现都不再自动加 `Bearer`。

## 端点覆盖全局

同一个参数可能来自两个地方：端点自己写的，和 `agent.*` 里的全局值。规则是端点优先、全局兜底。`max_tokens`、`thinking_budget` 用端点的，没写就用 `agent.max_tokens`、`agent.thinking_budget`。请求头是特例：端点的头先占位，全局的只补端点没有的同名项。思考档位不走这条两层规则，它是四层，见下一节。

合成动作都在 `build_endpoints` 里，全局与端点的字段在那里合成一份 `EndpointConfig`（住 `wem-provider/src/endpoint_config.rs`，业务造，provider 读）。

## 思考档位：四档，四层，夹取要看得见

思考只有四档：`off`、`low`、`medium`、`high`。没有「没指定」这一说——除了不思考，总会落到一档上。

一个模型支持哪几档写在它的能力里：`thinking_levels`，空数组就是这个模型不思考。`off` 不用写，关闭恒可选。

生效的是哪一档，按四层取第一个指定了的：

1. 会话：`sessions.create` 与 `sessions.set_model` 的 `thinking`（TUI 在 `/model` 浮层里改的就是它）；
2. 模型：`models[].thinking`，这个模型自己的默认档；
3. 端点：端点条目的 `thinking`；
4. 全局：`[agent].thinking`，不写就是 `medium`。

所以「会话没设思考档位」的结局不是「不发参数、用服务端默认」，而是落到下面三层里第一个写了的，一层都没写就是 `medium`。

要的档模型不支持时**向上夹到最近的可用档**，往上没有可用的就退成 `off`。只向上不向下：要 `high` 而模型只有 `low`，悄悄换成 `low` 等于替用户改了主意，关掉并说出来更老实。

夹过不静默，但也不都是配置错：

- 名册行的 `thinking_source` 是 `clamped`（`thinking` 是夹取之后生效的那一档）；agent 快照的 `config` 只放会话级设定，不放生效档；
- 显式设的档被夹（会话、模型、端点三处之一）时，装配自检给一条 Warning：「模型 X 只支持 off / medium / high，请求的思考档 low 按 medium 生效」；全局默认被模型适配不报——用户什么都没设，只是默认按能力落在了这一档；
- `thinking_levels` 列出当前模型能选的档，客户端选档只在里面循环。

举个例子：模型声明 `["medium", "high"]`，端点写 `"thinking": "low"`，会话没设。四层里选中端点的 `low`，模型不支持，向上夹到 `medium`——名册显示 `thinking: "medium"`、`thinking_source: "clamped"`，自检报一条 Warning（端点显式写的档没落到），下一轮发的请求按 `medium`。全局默认 `medium` 撞上一个不声明思考档的模型（会话、模型、端点都没写）同样夹成 `off`、名册同样标 `clamped`，但不报自检：那是默认在按能力适配。

切模型不用重新设档。会话没设档，新模型按它自己的默认（没有就端点、全局）重新合流；会话设了档而新模型不支持，照样夹取并标出来。

合流只有一处：`agent/config.rs` 的 `resolve_thinking`。取接口那一轮（`Catalog::endpoint_api`）与名册、自检（`Catalog::resolve_window`）都调它，所以名册显示的就是本轮真正发出去的档。

写法：

```json
{
  "agent": {
    "thinking": "medium",
    "endpoints": [
      {
        "id": "glm",
        "thinking": "high",
        "models": [
          {
            "id": "glm-5.3",
            "thinking": "medium",
            "capabilities": {
              "context_window": 128000,
              "max_output": 16384,
              "input": { "text": true, "image": true },
              "thinking_levels": ["low", "medium", "high"],
              "cost": { "input_per_million": 2.5, "output_per_million": 10.0 }
            }
          }
        ]
      }
    ]
  }
}
```

端点、模型、`[agent]` 三处的 `thinking` 都可以不写；写了就是那一层的默认。

## Catalog：模型由哪家提供

装配时端点声明被读成一张表 `Catalog`，键是「端点 id + 归一模型名」：每个端点的每个模型是一条记录，存着这个模型的配置模板、它属于哪个端点、模型名和校验过的能力。表上还记着端点列表（按配置顺序，路由的候选与报错里的端点清单就是它）、这一版的默认选择、具名路由表。

同一个模型名可以声明在多个端点上——上面那份配置里 `openai` 和 `gateway` 都声明了 `gpt-4o`，路由 failover 正靠它。所以模型 id 只要求在同一端点内唯一：同一个端点里把 `gpt-4o` 和 `gpt-4o[1M]` 都写一遍才算重复，注册时点名是哪个端点的哪两个。模型名用 `normalize_model` 归一，带标注和不带的是同一个模型，查表时按归一名查。

## 名字怎么解析：一条规则

模型名有两种写法，规则只有一份，在 `Catalog::resolve`：

- `<端点 id>/<模型>`：固定那个端点。按第一个 `/` 切开，**只有第一段当端点**——模型 id 自带 `/` 时（聚合商的 `vendor/model-x`）后面的 `/` 原样留在模型名里。
- 裸模型名：全目录只有一家声明它才成立，用那一家。多家声明是歧义，报错点名各家、要求写成 `<端点>/<模型>`；谁都没声明就是未注册，报错列出可用的模型（`<端点>/<模型>` 全文）。名字区分大小写。
- 空串：这一版的默认模型（`[agent].model` 解析到的那一条；没配就是第一个注册的模型）。

路由名不是端点：`<路由名>/<模型>` 只有 `[agent].model` 与 `[agent].compaction.model` 认（见下一节），写到会话的 `model`、`/model`、harness 的 `model` 里会当场点名「'auto' 是路由名」。

解析还负责回答「窗口按谁算」。`resolve_window` 用同一条规则：空串走默认选择；写全名或唯一裸名时取解析到的那家的 `context_window`；裸名多命中时不猜——名字回配置里的写法、窗口为空，界面照实显示配置、预算退回全局额度，真正取接口那一轮把歧义报出来。要窗口就得写全名。

## 默认选择：`[agent].model` 与压缩模型

`[agent].model` 与 `[agent].compaction.model` 的写法是上面两种再多认一种 `<路由名>/<模型>`，入口是 `Catalog::parse_selection`：

- `openai/gpt-4o` = 固定 `openai` 这一家，那家得声明这个模型；
- `auto/gpt-4o` = 走 `auto` 这条路由，路由里得至少有一家声明它；
- `gpt-4o` = 裸模型名，全目录唯一声明时落到声明它的那个端点。

解析出来的选择一定是具体的：`ModelSelection { path, model }`，`path` 是 `Endpoint(id)` 或 `Route(name)`，`model` 是首选条目声明的原名（带 `[1M]` 这类标注）。所以写裸名、写全名、写路由三种写法最后都指到确定的端点。

写错在注册时就报错，不等第一轮：端点没声明（点名它声明了什么）、路由里没人声明（点名各家声明了什么）、裸名多命中（点名 `A`、`B` 两家并要求写全名），都带 `[agent].model = "…" 无效：` 前缀。左边既不是端点也不是路由、大小写对不上时，还会点名对得上的那个写法。

## 路由：一串端点，按顺序试

```json
"routes": { "auto": { "endpoints": ["openai", "gateway"] } }
```

路由就是一张端点名单，数组顺序是试的顺序。**候选是名单里声明了这个模型的那几家**：没声明这个模型的端点跳过——把 `gpt-4o` 发给只声明了别的模型的端点，是拿别家的模型名去调它。名单里两家都声明 `gpt-4o` 时两家都是候选，先写的先用；只有先写的没声明、后写的声明了，就轮到后写的。

`Catalog::resolve_selection` 为每个候选造一份本轮的模型接口（每家按它**自己声明**的模型名发请求），包进 `AutoRouteProvider`：按顺序试，第一家失败记下错误换下一家，第一家成功就返回并记成「最近服务的那一家」，全部失败交回最后一次的错误。名单里一家都没声明这个模型时，报错点名路由、模型和各家声明了什么。

选择的名字与窗口按第一个候选算——路由先试的就是它。挑选规则只有这一种，没有接口：按健康度或成本挑的需求出现时再抽，配置里不预付字段。

## 固定一家

左边写端点 id 时，交出去的是 `Endpoint`：`id`、`base_url`、`credential`、`api` 四个字段，自己实现 `ModelApi`，把调用转给里面的实现，`name()` 回 `id`。它失败就是失败，不换别家，这是与路由最要紧的差别。

写端点时还要查一遍这个端点有没有声明那个模型。没声明就报「端点 'x' 没声明模型 'y'（它声明的是：…）」，不悄悄换一家。点名的意思是「我知道这家支持它」，配错了要让人看见。

## 会话与 harness 里写哪个模型

会话配置与 harness 配置里的 `model` 与 `/model` 清单是同一套写法：`<端点 id>/<模型>` 或裸模型名，规则还是 `Catalog::resolve` 那一条。空串表示跟随全局默认（`[agent].model`）。

落进配置的是能唯一指到那个模型的最短写法（`Catalog::model_reference`）：全目录只有一家声明这个模型时是裸模型名，多家声明同一模型时是 `<端点 id>/<模型>`。这样 roster 读起来还是 `gpt-4o`，而两个端点都声明 `gpt-4o` 时不会丢信息。`/model` 选中的清单条目原样发回来也不用改写法：端点前缀与裸名都认。

## ConfigSelector 怎么答

core 每个 Step 开始时调一次 `ModelSelector::resolve(agent_id)`，业务侧实现它的是 `ConfigSelector`。它先看这个 agent 有没有自己点过模型名（`/model` 改的就是它）：点过就按上面的规则找到那一条，包上端点 id 交出去；没点过就看这一版的默认选择，走「固定或路由」的分岔。

温度和生效的思考档位在造实例前写进 `EndpointConfig`：温度是端点写死的优先，档位是四层合流、夹取之后的那一档。造出来的实例活到这一步结束；快照与配置都没变时选择器把上一次的实例还回来（`Arc::ptr_eq` 相同的那个），所以正常的步不会重建客户端、丢连接复用。

## 什么时候生效

热重载是整份换：`Catalog`、默认选择、路由表、压缩选择都在同一份快照里，读的一方要么全旧要么全新。

生效时机是下一个 Step 边界。正在进行的这次调用不打断，它沿用调用开始时拿到的 `Model`；改配置、`/model` 换模型、改思考档位、改模型声明的上下文窗口，都在下一步开始读到新值（不必等这一轮跑完）。

## 压缩那一路

`[agent].compaction.model` 与主模型同一种写法，用的是同一个解析入口 `Catalog::parse_selection`，校验也是同一档：写错（端点没声明、路由里没人声明、裸名多命中、写法错）就在注册时（启动装配、写盘、热重载）报 `[agent].compaction.model = "…" 无效：…`，不悄悄当没配——压缩是用户点名的一路，配了却没用上要当场看见。没配或空串才是 `None`，沿用会话这一轮用的模型。它落在配置快照的 `compaction_selection` 里，与模型表同一批解析、同一批替换。

装配时 `compaction_api_for` 按它造一份模型接口，走同一条选择逻辑（写路由就是给压缩也配上 failover）。手动 `/compact` 和后台摘要都用这一份。接口与模型必须成对，拿本轮的接口去调别家模型的名字只会反复 400。

## 界面怎么读写

客户端不直接碰 `wem.json`，走 daemon 的四个方法：`agent.config.read` 读文件当前内容（密钥打码），`agent.config.write` 只覆盖 `endpoints`、`model`、`max_tokens`、`mcp_servers` 四个字段，其余原样保留，写盘前先校验再原子落盘。`agent.endpoint.models` 是「从服务商拉取」，`agent.model.list` 回可路由的模型名与当前选择。

`agent.model.list` 的 `models` 里每一条的 `model` 都是 `<端点 id>/<模型>`，同名模型声明在两个端点上就各占一条，按大小写不敏感的字典序排；每一条还带这个模型能选的思考档（`thinking_levels`）与「会话不设档时会落哪一档」（`thinking`，按上面的四层合流、夹取之后），`/model` 浮层顺手调档读的就是这两项。`model` 是这一版的默认选择（`<端点或路由>/<模型>`，模型部分用声明的原名），没配选择时是第一条已注册模型的名字。

「从服务商拉取」打的是 `GET {base_url}/models`（Anthropic 兼容端点按候选列表试：`{base_url}/models`、`{base_url}/v1/models`、同一主机的 `{origin}/models`（Bearer）；全部 404 时明说该地址没有列表接口、要手工填模型 id），拉回来的只是名字，不带能力。这些名字进表单当候选，选中之后要在表单里把能力补齐，谁都不许拿它去填 `capabilities`。

手工改文件也行：daemon 监听配置目录，300ms 防抖后重载，装配失败就保留旧配置、记一条警告。旧键在读取时直接报错并点名新写法：`thinking_enabled` / `reasoning_effort` 改成了 `thinking`。模型能力里的旧键 `reasoning` 是例外——老配置每个模型都带着它，报错会让 daemon 起不来，所以读的时候在内存里换成 `thinking_levels`（`true` 当作支持 low / medium / high，`false` 当作不思考；已经写了 `thinking_levels` 的以它为准），并记一条 warn 提醒改写；界面读到、写回的都已是新写法，保存一次就落盘。

## 接一家新服务商

说的是三种协议之一，就只需要写一条端点：`id`、`name`、`base_url`、`protocol`，选 `api_key` 或 `env_key`，把模型和能力写进 `models`，再在 `[agent].model` 写上选择串（全目录只有这一家声明这个模型时写裸模型名也行）。想先验证地址和凭据，用「从服务商拉取」试一次，成功了再发真实消息。

说一种全新协议，要动三处：`wem-protocol` settings 的 `ModelApiKind`（`settings/provider.rs`，配置文件形状）与 `wem-provider` 的 `ModelApiKind` 各加一个变体，daemon 的 `config/translate.rs` 补一条对应；`wem-provider` 的 `model_api/` 下加一个实现、`factory.rs` 的 `build_model_api` 里按新变体造它。业务这边不动，它只认 `ModelApi` 这一个接口。
