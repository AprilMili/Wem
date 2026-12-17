# 模型接口这一层：core 怎么跟一家模型服务说话

模型不在进程里，得发 HTTP 出去。可三家的报文格式各不相同：OpenAI 的 chat completions、OpenAI 的 responses、Anthropic 的 messages，同一句话要用三种写法。core 里专门有一层管这件事，它把「我们想说什么」翻译成那家的报文，再把回复翻译回来。

这一层对外只有一个契约 `ModelApi`，对内是三个实现。循环只认这个契约，所以换一家、换一种协议，循环一行都不用改。

## 契约：三个方法

```rust
#[async_trait]
pub trait ModelApi: Send + Sync {
    async fn stream_generation(&self, system: &str, messages: &[ModelMessage], tools: &[ToolDef])
        -> Result<GenerationStream, ModelApiError>;

    async fn complete_generation(&self, system: &str, messages: &[ModelMessage], tools: &[ToolDef])
        -> Result<String, ModelApiError>;

    fn name(&self) -> Option<String> { None }
}
```

`stream_generation` 拿一段流，循环边收边解析，界面上逐字出现的就是它给的。`complete_generation` 拿一段完整文本，摘要这类调用用它：压缩要复用前缀缓存，少带一段工具定义，整段历史就会按全价重算，所以两个方法的参数完全一样。

`name` 是这一层唯一「说自己是谁」的地方。协议实现本身不知道自己叫什么，端点 id 是外面那一层挂上去的，所以它默认回 `None`，由包装它的那一层覆盖成真实名字。界面上要显示「现在实际是哪家在服务」，只能问它，从配置反推的话，切过去之后界面还显示旧的。

## 进来的和出去的

进来的是三样：`system`（系统提示词）、`messages`（`ModelMessage`，喂给模型的那份消息）、`tools`（`ToolDef`，工具声明）。

`ModelMessage` 是「给模型看的那一份」，跟落账的 `LedgerMessage` 不是同一个东西：账本记的是发生过什么，模型看的是这次该带什么。两者的字段不一样，转换在装配上下文那一步做。

出去的是 `GenerationStream`，里面是一串事件：文本增量、思考增量、工具调用、用量、结束原因。循环不解析报文，只消费这些事件，所以三家的差异到这一层就止住了。

## 三个实现

| 实现 | 对应的报文 |
| --- | --- |
| `OpenaiCompletions` | OpenAI 的 chat completions |
| `OpenaiResponses` | OpenAI 的 responses |
| `AnthropicMessages` | Anthropic 的 messages |

它们各自持有 HTTP 客户端和配置，各自负责「组请求、发、判错误、解流」。共用的部分（重试、错误映射、限流解析）不在它们里头，是 `model_api/http.rs`、`model_api/retry.rs` 里的普通函数，三个实现各自调用。这样共用逻辑能单独测，三个实现之间也没有父子关系。

## 构造输入：EndpointConfig

core 不认识配置文件，它收的是一份已经算好的 `EndpointConfig`：地址、凭据、用哪个模型、生成参数（温度、输出上限）、思考参数、请求头、以及「这个模型不支持图片时该说一句什么」。

这份配置一个 Turn 只解析一次。循环在 Turn 开始时拿到它，造出一个 `ModelApi` 实例，这个实例活到这一轮结束，中间不再读配置。所以改配置只影响下一轮，正在跑的这一轮不受打扰。

造实例的造法是 `ModelApiFactory` 交进来的，装配时由业务给，测试给一个按脚本吐事件的闭包。这样 core 不用认识「配置怎么变成对象」，测试也不用起真服务。

## 能力：ModelCapabilities

`ModelCapabilities` 描述这个模型能干什么：窗口多大（`context_window`）、一次最多输出多少（`max_output`）、能收什么（`input` 的 `text` 与 `image`）、会不会思考（`reasoning`、`thinking_levels`）、多少钱（`cost`）。

它挂在 `TurnModel` 上，循环用它做两件事：算这一轮的上下文预算，判断图片能不能送进去。窗口和输出上限没有可以猜的默认值，写错了压缩和计量全按错的数算，所以 core 不给兜底，业务在装配时校验，缺了当场报错。

## 循环怎么拿到它

每个 Turn 开始时，循环调一次 `ModelRouter::resolve(agent_id)`，拿到一个 `TurnModel`：

```rust
pub struct TurnModel {
    pub endpoint: String,              // 哪个端点在服务，只用于显示与记账
    pub model: String,                 // 模型名
    pub api: Arc<dyn ModelApi>,        // 这一轮就用它发请求
    pub capabilities: ModelCapabilities,
}
```

循环只认 `api` 和 `capabilities`，`endpoint` 与 `model` 原样记进用量事件，界面和日志靠它们。路由失败时拿到的是 `RouteFailure`：请求的模型名、能查到的能力（查不到就是 `None`）、失败原因。循环会记一条警告，然后按这份事实继续组装上下文，报错时能把因对上。

## 这一层不认识什么

它不知道端点 id 从哪来、不知道选择串怎么解析、不知道配置文件长什么样、不知道哪家便宜。这些全在业务侧：`Endpoint` 把端点 id 和凭据包在 `ModelApi` 外面，`Catalog` 记着哪个模型由哪个端点提供，`parse_model_selection` 把 `openai/gpt-4o` 这样的字符串读成「固定这家、用这个模型」。

一句话：这一层只回答「怎么跟一家模型服务说话」，不回答「该跟哪家说」。
