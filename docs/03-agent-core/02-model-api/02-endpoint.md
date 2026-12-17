# 端点：地址、凭据和能力声明

要接一家服务商，先得回答三件事：请求发到哪、拿什么凭据、这家有哪些模型、每个模型能干什么。这些答案写在 `wem.json` 的 `[agent].endpoints` 里，一个端点一条。我们的代码里没有内置的端点表，一个都没配就等于没有模型可用，装配时会报「未配置 `[agent].endpoints`」。

下面是一份配了两个端点的配置，一个说 Responses 协议，一个说 Chat 协议；模型的 `capabilities` 那段是必填的，下一节说为什么。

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
              "reasoning": false,
              "thinking_levels": [],
              "cost": { "input_per_million": 2.5, "output_per_million": 10.0 }
            }
          }
        ]
      },
      {
        "id": "local-qwen",
        "name": "Local Qwen",
        "base_url": "http://127.0.0.1:11434/v1",
        "protocol": "chat",
        "models": [
          {
            "id": "qwen3-coder",
            "capabilities": {
              "context_window": 131072,
              "max_output": 8192,
              "input": { "text": true, "image": false },
              "reasoning": false,
              "thinking_levels": [],
              "cost": { "input_per_million": 0.0, "output_per_million": 0.0 }
            }
          }
        ]
      }
    ]
  }
}
```

## 一个端点的字段

`id`、`name`、`base_url`、`protocol` 四项必填。`id` 是端点标识，选择串和日志都用它；`name` 是给人看的名字；`base_url` 是接口根地址；`protocol` 是这家说哪种方言，取值 `chat`、`responses`、`anthropic_messages`，对应内核的 `ModelApiKind`。协议的写法就这三个，前文说过的三家报文各占一个。

剩下的字段都是可选：`api_key`、`env_key` 是凭据的两种给法；`models` 是这家可用的模型列表；`reasoning_effort`、`thinking_enabled`、`thinking_budget` 是思考参数的局域值；`max_tokens`、`temperature` 是局域请求默认；`http_headers`、`env_http_headers` 是额外请求头；`allow_empty_signature` 是 Anthropic 系思考回传的兼容开关。这些局域字段怎么覆盖全局值，下面「端点覆盖全局」一节讲。

## 模型要写能力，缺了当场拒

`models` 的每一项是 `{"id": "...", "capabilities": {...}}`。能力整块必填，六项一个不少：`context_window`、`max_output`、`input`（`text` 与 `image` 两个布尔）、`reasoning`、`thinking_levels`、`cost`（每百万 token 的输入与输出价）。没有默认值这回事：整块没写，装配时按模型名报「缺能力声明」；`context_window` 或 `max_output` 是 0，也报错并点名缺的是哪一项。

这么严是因为窗口和输出上限没有可以猜的默认值：窗口写错，压缩和计量全部按错的数算；输出上限写错，请求发不出去。所以能力是用户声明、注册时校验，`Catalog::from_endpoints` 这一处卡住，后面所有地方都读注册时校验过的那一份，不再从别处兜底。

`input.image` 决定这个模型能不能收图。装配时把声明了图片输入的模型收成一个集合（`EndpointInfo::vision_models`，模型名先经 `normalize_model` 剥掉 `[1M]` 之类的展示标注），请求时模型不在集合里，图片块就降级成一段文字，那段文字由业务侧的 `PromptText` 给（内核的 `EndpointConfig.no_vision_text`），内核不定这句话。模型名带展示标注不影响请求，`normalize_model` 在请求前会剥掉 `[...]` 后缀，deepseek 的 Responses 端点带着标注会直接 400，所以这一步三家统一做。

## 凭据：明文或环境变量

凭据二选一，配字段就是说明意图：`api_key` 直接写明文，`env_key` 写环境变量的名字，运行时读那个变量。两者都没写也是合法配置，表示这一家不要鉴权，ollama、vLLM 这类本地服务就是这样。两者都写时，非空明文优先于环境变量。

装配时它们被收成内核的 `Credential` 枚举：明文是 `Credential::Inline`，环境变量是 `Credential::Env`，两个都没有是 `Credential::Inline("")`，这段判定在 `catalog.rs` 的 `credential_of`。请求头上的两层也在一起：`http_headers` 是静态头，`env_http_headers` 写「header 名到环境变量名」的映射，值运行时读，敏感值不进配置文件。头里出现 `Authorization` 时算用户接管鉴权，三家实现都不再自动加 `Bearer`。装配前会用 `http::is_valid_header` 验一遍头名和头值，非法就地报错，不让它走到发请求那一步。

## 端点覆盖全局

局域优先、全局兜底，是这套配置的一贯做法。`max_tokens` 用端点的，没写就用 `agent.max_tokens`；`reasoning_effort`、`thinking_enabled`、`thinking_budget` 同样是端点有值就端点赢。请求头是特例：端点的头先占位，全局 `custom_headers` 只补端点没有的同名项，同名时不覆盖。`temperature` 只取端点的，全局 `agent.temperature` 没有读取点，请求的温度来自会话配置。

`allow_empty_signature` 是端点自己的布尔值，不跟全局挂钩。它管的是 Anthropic 系的无签名思考块：默认投影成普通文本块，置 true 则按空签名的 `thinking` 块保留，给接受空签名的兼容端点用。这几个合流动作都在 `wem-agent/src/agent/endpoints/router.rs` 的 `build_endpoints` 里，全局与端点的字段在那里合成一份内核的 `EndpointConfig`。

## 从配置到 ModelApi

配置是给人和表单看的，内核的构造输入是另一份形状。`EndpointInfo` 是 `wem-protocol` 的配置形状，`EndpointConfig` 是 `wem-agent-core` 的构造输入，长什么样在上面那些字段的基础上多带了几样合流后的结果：`wire`、`api_key`、`base_url`、`model`、`max_tokens`、`http_headers`、`temperature`、`reasoning_effort`、`thinking_enabled`、`thinking_budget`、`vision_models`、`allow_empty_signature`、`no_vision_text`。它一个 Turn 解析一次，构造时就定死模型和生成参数，这个实例活到这一轮结束，中间不再读配置。

拿一份 `EndpointConfig` 造实现是 `build_model_api` 的活，按 `EndpointConfig.wire` 认出的协议分派：`chat` 造 `OpenaiCompletions`，`responses` 造 `OpenaiResponses`，`anthropic_messages` 造 `AnthropicMessages`。装配处通过 `ModelApiFactory` 交造法，生产用 `WireFactory`，测试给一个按脚本吐事件的闭包，不用改一行生产代码就能替掉这一层。

内核的 `ModelApi` 只回答三件事：`stream_generation` 拿一段流、`complete_generation` 拿一段完整文本、`name` 报这一路是谁在服务。`complete_generation` 与流式接口同形，也收 `system`、`messages`、`tools`，因为摘要这类调用要复用前缀缓存，少带一段工具定义，整段历史就按全价重算。`name` 默认回 `None`：协议实现不认识自己的名字，端点 id 由外面那一层挂上去，下一节的选择层会说。

`wem-agent` 那边还有个薄包装 `Endpoint`，字段是 `id`、`base_url`、`credential`、`api`，自己实现 `ModelApi` 并把调用转给里面的实现，`name` 回的就是 `id`。界面要显示「现在实际用的是哪一家」，只能由它自己说，从配置反推的话，切过去之后界面还显示旧的。

## 探模型列表

配置界面的「从服务商拉取」背后是 `discovery::fetch_model_list`，打的是 `GET {base_url}/models`。三家协议的模型列表端点形状一致，回 `{"data":[{"id": ...}]}`，鉴权头各自跟随消息端点：Chat 与 Responses 用 Bearer，Anthropic 用 `x-api-key` 加 `anthropic-version`。拉取成功同时说明地址和 key 都配对了，所以它兼作一次连接测试，401、403 的报错里会补一句提示去查 key。

两个兼容性处理在这里：Anthropic 兼容端点的 `base_url` 可能带 `/v1` 也可能不带，所以 `anthropic_models_candidates` 会按两种写法各试一个候选，取第一个有数据的；有的平台把 404 包成 HTTP 200 的空壳（智谱的 Anthropic 端点就是），`data` 数组为空就继续试下一个候选。

拉回来的只是名字，不带能力。这些名字进表单当候选，用户选中之后要在表单里把能力补齐，谁都不许拿它去填 `capabilities`，缺了注册时照旧按模型名报错。

## 界面怎么读写

三个客户端都不直接碰 `wem.json`，它们走 daemon 的四个 RPC。`agent.config.read` 读的是文件当前的内容，`api_key` 与 MCP 的密钥打码成 `***` 加尾四位，原文不出 daemon。`agent.config.write` 只覆盖 `endpoints`、`model`、`max_tokens`、`mcp_servers` 四个字段，其余（hooks、手写注释）原样保留；打码值原样回传算「没改动」、按 id 找回旧真值，回传空串算清除这个 key。写盘前先校验再原子落盘，构建失败时磁盘和运行时都还是旧的。

`agent.endpoint.models` 是「从服务商拉取」，参数是表单当前填的 `id`、`protocol`、`base_url`、`api_key`（打码值按已保存的真 key 还原），拿到表单值去探测，所见即所测。`agent.model.list` 回可路由的模型名与当前的默认选择，给客户端的模型下拉用。

手工改文件也行：daemon 监听配置文件所在目录，300ms 防抖后重载，装配失败就保留旧配置、记一条警告。旧键在读取时直接报错并点名新写法：`providers` 改成 `endpoints`，端点的 `wire` 改成 `protocol`，`default_model` 改成 `model`。

## 接一家新服务商，要做的事

如果这家说三种协议里的一种，只需要写一条端点：填 `id`、`name`、`base_url`、`protocol`，选 `api_key` 或 `env_key`，把模型和它们的能力写进 `models`，再在 `[agent].model` 里写上要用的选择串（写法见下一节）。想先验证地址和凭据，用配置界面里的「从服务商拉取」试一次，成功了再发一条真实消息。

如果这家说一种全新的协议，三处要动：`ModelApiKind` 加一个变体，`wem-agent-core/src/model_api/api/` 下加一个实现 `ModelApi` 的文件把内部消息投影成新协议、把响应解析成 `GenerationEvent`，`build_model_api` 里按新变体造它。改完配置、`Catalog`、循环都不动，它们只认 `ModelApi` 这一个接口。
