# 选择串与路由：这一轮用哪家的哪个模型

`wem.json` 里写 `"agent": { "model": "auto/gpt-4o" }` 或者 `"model": "openai/gpt-4o"`，看着差不多，意思不一样：前一个说「这轮从 `auto` 这条路由里挑一家」，后一个说「固定 `openai` 这一家」。

这一层的全部工作就是把这一串名字读成「走哪一路、用哪个模型」，然后在每一轮开头交出一个能直接调用的模型接口。端点怎么配在上一节，这一节管选择。

下面是一份把两样都写上的配置：默认走 `auto` 这条路由，压缩这一路固定在 `gateway`。

```json
{
  "agent": {
    "model": "auto/gpt-4o",
    "routes": {
      "auto": { "endpoints": ["openai", "gateway"] }
    },
    "compaction": { "model": "gateway/gpt-4o" }
  }
}
```

## 一串名字怎么读

`[agent].model` 与 `[agent].compaction.model` 是同一种写法，全仓只有一个解析入口 `parse_model_selection`，在 `wem-agent/src/agent/endpoints/selection.rs`。写法是 `<端点或路由>/<模型>`：按第一个 `/` 切开，左边那一半先查 `[routes]` 里的路由名，再查端点 id；右边是模型名。

解析的结果是 `ModelSelection { path, model }`，其中 `path` 是 `ModelSelectionPath` 的两种之一：`Endpoint(id)` 表示固定这一家，`Route(name)` 表示这条具名路由。

左半查不到、缺 `/`、模型名为空，都点名报错并列出可用的路由与端点。报错是故意不静默退回默认的，配置写错就该当场说出来。

左边能写路由名这件事说明了一个取舍：路由名与端点 id 撞名时，路由优先。同一个名字既可以是路由也可以是一个端点，但只有一种解释，我们选先查路由。

## 路由：一串端点，按顺序试

`[routes.auto] = { "endpoints": ["openai", "gateway"] }` 是一条具名路由，`RouteConfig` 的全部内容就是这一张端点名单，数组顺序就是试的顺序。

写成路由选择时，`Catalog::resolve_selection` 为名单里的每个端点造一份本轮的模型接口，包进 `AutoRouteProvider`，配上一个 `RoutePolicy`（默认是 `InOrder`，按名单顺序试）。

`AutoRouteProvider` 在建立流那一步就逐家试：第一家失败记下错误、换下一家，第一家成功就返回并把它记成「最近服务的那一家」。

全部失败时交回最后一次尝试的错误；配置里一家都没有，交回一条明说的错误而不是 panic。

它的挑选规则是可注入的接口 `RoutePolicy`，默认的 `InOrder` 就够用。要按健康度或成本挑，那是业务的事，换一个策略就行。

`AutoRouteProvider::name()` 回答的是「最近一次真正服务的是哪一家」，还没发过请求时是 `None`。

这一路是给界面用的：它只随用量事件原样报到界面，内核不解释，也不拿它做判断。路由定完这一轮就冻结，换一家只发生在下一轮的求解里。

## 固定一家：Endpoint

左边写的是端点 id 时，选择固定在那一家。`Catalog::resolve_selection` 交出去的是 `Endpoint`：`id`、`base_url`、`credential`、`api` 四个字段，自己实现 `ModelApi`，把调用转给里面的实现，`name()` 回 `id`。

它失败就是失败，不换别家，这是与路由最要紧的差别。

写端点时还会查一遍这个端点有没有声明那个模型：`EndpointInfo.models` 里找不到就报「端点 'x' 没声明模型 'y'（它声明的是：…）」，不会悄悄换一家。因为点名的意思是「我知道这家支持它」，配错了要让人看见。

## 模型表：Catalog

上面那些选择背后是一张注册表 `Catalog`。它在装配时从端点声明建起来：每个端点的每个模型成为一条 `ModelEntry`，存着这个模型的 `EndpointConfig` 模板、它所属的 `EndpointInfo`、规范模型名和校验过的能力声明。

同时存下配置里的端点列表（按配置顺序，路由的候选就是它）、这一版的默认选择、具名路由表，以及没有默认模型时能稳定回退的第一个已注册模型。

注册时两条硬规矩。同一个规范模型名出现在两个端点，直接报装配错误并点名两个端点，不静默覆盖；能力缺块或缺项（`context_window` 或 `max_output` 为 0），按模型名报错。

模型名用 `normalize_model` 归一，带 `[1M]` 标注和不带标注的是同一个模型，`resolve` 与 `capabilities` 都按归一名查。

表上的查询分几种粒度：`resolve(model)` 查一条（空串落到默认模型）；`capabilities(model)` 读它注册时校验过的那一份，没有兜底，未注册回 `None`。

`context_budget_tokens(model)` 读窗口；`list_models()` 列出全部可路由的名字给 `/model` 命令；`provider_count()` 与 `provider_ids()` 给重载摘要与端点名单。

`resolve_window(config_model)` 把「配置里的模型名到实际模型名加窗口」这一对一次算出来，空串落默认这个判据只在它一处。

## 一轮怎么选出这个模型接口

Turn 是路由的冻结边界。内核的 `AgentLoop` 在每个 Turn 开始时调一次 `ModelRouter::resolve(agent_id)`。

这个接口有两个方法，`resolve(agent_id) -> Result<TurnModel, RouteFailure>` 和 `fallback(agent_id) -> Option<TurnModel>`，住在 `wem-agent-core/src/agent/runtime/model_router.rs`。

内核不认配置、不认端点，它只要一个 `TurnModel`：`endpoint`、`model`、`api`（`Arc<dyn ModelApi>`）、`capabilities`（那份能力声明）。

实现 `ModelRouter` 的是业务侧的 `RegisteredRouter`，它手里有三样：配置快照 `ConfigSnapshot`、逐 agent 的活配置表 `AgentConfigTable`、以及主 agent 在这张表里的键。

`agent_id` 是空串时它换成主 agent 的键（这是业务约定，内核传空串就表示「主 agent」），然后在活配置表里读这个 agent 的 `AgentConfig`：上面可能点了一个模型名（`/model` 改的就是它）、温度、思考档位。

真正干活的是 `Catalog::resolve_turn(model, temperature, thinking)`。agent 自己点了模型名就走 `resolve_by_model`，按模型名找到声明它的那个端点，包上端点 id 交出去；没点名就看这一版的默认选择（`[agent].model` 解析出来的那一条），在 `resolve_selection` 里分 `Endpoint` 与 `Route` 两种处理。

温度与思考档位在造实例前写进 `EndpointConfig`（`EndpointConfig::for_turn`），端点自己定的温度优先。这个 `ModelApi` 实例活到这一轮结束，Turn 内所有 Step 共用它，中途改配置不影响本轮。

路由失败也是要往下走的一段事实。`RouteFailure` 带三样：请求的模型名（空串落过默认之后的名字，报错要靠它）、这个模型声明的能力（失败路径里查不到就是 `None`，按全局默认窗口组装）、还有失败原因。

内核拿到失败会记一条警告，然后按这份事实继续按同一个模型名组装上下文，报错时能把因对上。

## 窗口与备选

路由成功时 `TurnModel.capabilities.context_window` 是模型声明的窗口。业务侧的 `context_limits` 是另一回事：它按主 agent 与子 agent 各给一个上限，装配时算成一个 `context_max_tokens` 交给内核。

内核在 Turn 开头用 `effective_context_budget_tokens(model_window, context_max_tokens)` 把两个数取小。窗口没拿到时按 `DEFAULT_MAX_CONTEXT_TOKENS`（200000）兜底，配置为 0 或没配就听窗口的。这个数是这一轮装配上下文的预算，`Turn` 里存的就是它。

备选模型由 `ModelRouter::fallback(agent_id)` 给，来源是 `AgentConfig.fallback_model`。内核在主模型的重试耗尽后问一次它：拿到了就换它的 `TurnModel` 再试一次，已经试过备选就不再换；没配或备选未注册就是 `None`。

这个接口没有默认实现，新的 router 得明确写一次 `None`，免得无意中丢掉容灾。

## 压缩这一路

`[agent].compaction.model` 与 `[agent].model` 一样写 `<端点或路由>/<模型>`，解析用的是同一个 `parse_model_selection`。

它落在配置快照里的 `RuntimeConfig.compaction_selection`（`Option<ModelSelection>`），与模型注册表同一批解析、同一批替换；解析失败就是整份重载失败。没配就是 `None`，沿用会话这一轮用的模型。

装配时 `session_deps.rs` 的 `compaction_api_of` 按它造一份模型接口：拿 `catalog.resolve_selection` 走同一条选择逻辑，温度与思考档位取这个 agent 的。造不出或没配就是 `None`，调用方退回本轮模型。

手动 `/compact` 走的是同一份选择（`session/conversation.rs`），后台摘要也是。这与路由的意义一样：接口与模型必须成对，拿本轮的接口调别家模型的名字只会反复 400。

## 换模型什么时候生效

热重载就是一份新的 `RuntimeConfig` 整体换掉旧的：`Catalog`、默认选择、路由表、压缩选择都在同一份快照里，读的一方要么全旧要么全新。

生效时机是下一个 Turn：每一轮开头问一次 `ModelRouter::resolve`，正在跑的 Turn 不打断，它沿用上一轮拿到的 `TurnModel`。

`Catalog::resolve_route` 是另一条只关心模型与接口的路，返回值是模型名加 `Arc<dyn ModelApi>`，不包端点 id；手动 `/compact` 没配 `compaction.model` 时用的就是它（`session/conversation.rs`）。需要知道走的是哪个端点就走 `resolve_turn`，它多返回一个端点 id，界面上的「现在是哪家在服务」靠它。

回到开头那两串名字：`auto/gpt-4o` 在 `resolve_turn` 里走向一条路由，逐步试；`openai/gpt-4o` 走向一个固定端点，不换。名字怎么读只有一处，走哪一家只有一处，这一轮用的是谁，由 `TurnModel` 一直带到这一轮结束。
