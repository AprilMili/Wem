# 端点与选择：接一家服务商，让 agent 用上它

接一家服务商要回答三个问题：请求发到哪、拿什么凭据、这家有哪些模型。让 agent 用上它还要再答一个：这一轮用哪个模型。这篇讲这四件事在 `wem.json` 里怎么写、装配时怎么变成可调用的对象。

## 端点：一家一条

`[agent].endpoints` 里一个端点一条，配了两个端点的样子：

```json
{
  "agent": {
    "model": "openai/gpt-4o",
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
              "reasoning": false,
              "thinking_levels": [],
              "cost": { "input_per_million": 2.5, "output_per_million": 10.0 }
            }
          }
        ]
      }
    ]
  }
}
```

`id`、`name`、`base_url`、`protocol` 四项必填。`id` 是端点的标识，选择串和日志都用它；`protocol` 说这家讲哪种方言，取值 `chat`、`responses`、`anthropic_messages`，对应 core 的三个实现。

`models` 每项是「模型名加能力」。能力整块必填，六项一个不少：窗口、输出上限、能收什么、会不会思考、思考档位、价格。

## 能力为什么必填

因为窗口和输出上限没有可以猜的默认值。窗口写错，压缩和计量全按错的数算；输出上限写错，请求发不出去。所以业务在装配时校验：整块没写，按模型名报「缺能力声明」；`context_window` 或 `max_output` 是 0，报错并点名缺哪一项。

校验只在 `Catalog::from_endpoints` 这一处做，过了之后所有地方都读注册时校验过的那一份，不再从别处兜底。

## 凭据：明文或环境变量

`api_key` 写明文，`env_key` 写环境变量的名字，运行时读那个变量。两者都没写也合法，表示这一家不要鉴权，ollama、vLLM 这类本地服务就是这样。两者都写时，非空明文优先。

装配时它们被收成 core 的 `Credential` 枚举，明文是 `Inline`，环境变量是 `Env`。请求头同理：`http_headers` 是静态头，`env_http_headers` 写「头名到环境变量名」的映射，值运行时读，敏感值不进配置文件。头里出现 `Authorization` 就算用户接管鉴权，三家实现都不再自动加 `Bearer`。

## 端点覆盖全局

同一个参数可能来自两个地方：端点自己写的，和 `agent.*` 里的全局值。规则是端点优先、全局兜底。`max_tokens` 用端点的，没写就用 `agent.max_tokens`；思考参数（`reasoning_effort`、`thinking_enabled`、`thinking_budget`）同样。请求头是特例：端点的头先占位，全局的只补端点没有的同名项。

合成动作都在 `build_endpoints` 里，全局与端点的字段在那里合成一份 core 的 `EndpointConfig`。

## Catalog：模型由哪家提供

装配时端点声明被读成一张表 `Catalog`：每个端点的每个模型是一条记录，存着这个模型的配置模板、它属于哪个端点、规范模型名和校验过的能力。表上还记着端点列表（按配置顺序，路由的候选就是它）、这一版的默认选择、具名路由表。

两条硬规矩。同一个规范模型名出现在两个端点，装配直接报错并点名两个端点，不静默覆盖。模型名用 `normalize_model` 归一，带 `[1M]` 这类展示标注和不带的是同一个模型，查表时按归一名查。

## 选择串：这一轮用哪个

`[agent].model` 写成 `<端点或路由>/<模型>`。`openai/gpt-4o` 是固定 `openai` 这一家，`auto/gpt-4o` 是从 `auto` 这条路由里挑一家。

全仓只有一个解析入口 `parse_model_selection`，按第一个 `/` 切开，左边先查路由名、再查端点 id，右边是模型名。解析成 `ModelSelection { path, model }`，`path` 是 `Endpoint(id)` 或 `Route(name)`。

左边查不到、缺 `/`、模型名为空，都点名报错并列出可用的路由与端点。不静默退回默认，配错了就该当场看见。路由名与端点 id 撞名时路由优先。

## 路由：一串端点，按顺序试

```json
"routes": { "auto": { "endpoints": ["openai", "gateway"] } }
```

路由就是一张端点名单，数组顺序是试的顺序。`Catalog::resolve_selection` 为名单里每个端点造一份本轮的模型接口，包进 `AutoRouteProvider`，它按名单顺序试：第一家失败记下错误换下一家，第一家成功就返回并记成「最近服务的那一家」。全部失败交回最后一次的错误。

挑选规则只有这一种，没有接口：按健康度或成本挑的需求出现时再抽，配置里不预付字段。

## 固定一家

左边写端点 id 时，交出去的是 `Endpoint`：`id`、`base_url`、`credential`、`api` 四个字段，自己实现 `ModelApi`，把调用转给里面的实现，`name()` 回 `id`。它失败就是失败，不换别家，这是与路由最要紧的差别。

写端点时还会查一遍这个端点有没有声明那个模型。没声明就报「端点 'x' 没声明模型 'y'（它声明的是：…）」，不悄悄换一家。点名的意思是「我知道这家支持它」，配错了要让人看见。

## ConfigSelector 怎么答

core 每个 Turn 开始时调一次 `ModelSelector::resolve(agent_id)`，业务侧实现它的是 `ConfigSelector`。它先看这个 agent 有没有自己点过模型名（`/model` 改的就是它）：点过就按模型名找声明它的端点，包上端点 id 交出去；没点过就看这一版的默认选择，走上面那条「固定或路由」的分岔。

温度和思考档位在造实例前写进 `EndpointConfig`，端点自己定的温度优先。造出来的实例活到这一轮结束，Turn 内所有 Step 共用一个。

## 什么时候生效

热重载是整份换：`Catalog`、默认选择、路由表、压缩选择都在同一份快照里，读的一方要么全旧要么全新。

生效时机是下一个 Turn。正在跑的那一轮不打断，它沿用上一轮拿到的 `Model`；改配置、`/model` 换模型，都是下一轮开始才读到新值。

## 压缩那一路

`[agent].compaction.model` 与主模型同一种写法，用的是同一个解析函数。它落在配置快照的 `compaction_selection` 里，与模型表同一批解析、同一批替换；没配就是 `None`，沿用会话这一轮用的模型。

装配时 `compaction_api_of` 按它造一份模型接口，走同一条选择逻辑。手动 `/compact` 和后台摘要都用这一份。接口与模型必须成对，拿本轮的接口去调别家模型的名字只会反复 400。

## 界面怎么读写

客户端不直接碰 `wem.json`，走 daemon 的四个方法：`agent.config.read` 读文件当前内容（密钥打码），`agent.config.write` 只覆盖 `endpoints`、`model`、`max_tokens`、`mcp_servers` 四个字段，其余原样保留，写盘前先校验再原子落盘。`agent.endpoint.models` 是「从服务商拉取」，`agent.model.list` 回可路由的模型名与当前选择。

「从服务商拉取」打的是 `GET {base_url}/models`（Anthropic 兼容端点按候选列表试：`{base_url}/models`、`{base_url}/v1/models`、同一主机的 `{origin}/models`（Bearer）；全部 404 时明说该地址没有列表接口、要手工填模型 id），拉回来的只是名字，不带能力。这些名字进表单当候选，选中之后要在表单里把能力补齐，谁都不许拿它去填 `capabilities`。

手工改文件也行：daemon 监听配置目录，300ms 防抖后重载，装配失败就保留旧配置、记一条警告。旧键在读取时直接报错并点名新写法。

## 接一家新服务商

说的是三种协议之一，就只需要写一条端点：`id`、`name`、`base_url`、`protocol`，选 `api_key` 或 `env_key`，把模型和能力写进 `models`，再在 `[agent].model` 写上选择串。想先验证地址和凭据，用「从服务商拉取」试一次，成功了再发真实消息。

说一种全新协议，要动 core 三处：`ModelApiKind` 加变体、`model/api/` 下加一个实现、`build_model_api` 里按新变体造它。业务这边不动，它只认 `ModelApi` 这一个接口。
