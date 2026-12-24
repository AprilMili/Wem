//! Agent 工具 — 子 agent 的模型侧界面（归属会话域）
//!
//! 九个工具：spawn_agent（创建）、agent_list（查询）、send_to_sub_agent（主→子）、
//! send_to_main（子→主）、fork_current（fork 出生）、stop_sub_agent（打断当前
//! 一轮）、release_agent（释放池位）、agent_configure（运行中改子 agent 的模型与
//! 思考档）、source_set_enabled（可选来源渐进披露）。
//! 换模型分两头：子 agent 用什么模型、怎么装，归派发它的主 agent（spawn 的 harness /
//! config，运行中 agent_configure）；主 agent 自己的模型与思考档是人工操作（TUI 的
//! /model 按观察目标路由），不做成工具——换自己的模型是人对运行现场的干预，不是
//! agent 之间的事
//!
//! 子 Agent 不在 task 域：task_list / task_output / task_terminate 只服务
//! shell 域（后台命令）。子 Agent 是对话伙伴——发现用 agent_list，
//! 续聊用 send_to_sub_agent，释放用 release_agent；子 agent 用 send_to_main
//! 主动给主 agent 发消息，状态变化（回待机 / 失败 / 打断 / 释放）由通知通道告诉主 agent。
//!
//! 这些是 Agent 运行时协议操作：实现复用工具执行链，但子 Agent 本体由会话域管理，
//! 不作为工具来源安装。回调在构造时捕获，不经 ToolContext。

use async_trait::async_trait;

use schemars::JsonSchema;
use serde::Deserialize;
use wem_agent_core::model::ThinkingLevel;

use crate::agent::tools::{Tool, ToolContext, ToolResult, parse_tool_args, schema_for};

use super::control::SessionControl;
use super::harness::{HarnessConfig, HarnessSource};

// ─── spawn_agent ─────────────────────────────────────────────

/// spawn_agent 的起点上下文。两种起点共用同一条造人路径，只差初始上下文与身份段
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpawnOrigin {
    /// 白纸：只拿到任务书
    #[default]
    Fresh,
    /// 复制：克隆调用方此刻的完整上下文（全量继承、不裁剪、不重排），任务书接在后面
    Copy,
}

#[derive(Deserialize, JsonSchema)]
struct SpawnAgentArgs {
    /// 完整的任务描述（子 agent 的唯一输入——写清楚目标、边界、期望产出格式）
    task: String,
    /// 给这个子 agent 起个简短名字（2–6 词，如「文档审计」）——TUI 执行单元条、
    /// roster 与 agent_list 都显示它，之后可用它代替 id 寻址（send_to_sub_agent /
    /// release_agent）。本会话内需唯一；省略则无名字，只能按 id 寻址
    #[serde(default)]
    name: Option<String>,
    /// 可用工具名列表（缺省继承当前工具集；子 agent 不能再派发）
    #[serde(default)]
    tools: Option<Vec<String>>,
    /// 用哪一份 harness 配置（wem.json 的 agent.harness 段里的名字）装这个子 agent。
    /// 给了就按它装：模型、思考档、工具名单、角色说明、预算都从它来，缺的沿用
    /// 你自己的；不给就从你的配置派生。它必须是你的子集——工具超出你的可用范围、
    /// 预算超过你的、模型没注册，都会当场拒（不静默夹）。名字不存在时错误里会
    /// 列出可用的那几份。与 config 互斥，只能给一个
    #[serde(default)]
    harness: Option<String>,
    /// 当场给一份 harness 配置装这个子 agent，形状与具名预设相同：model（已注册的
    /// 模型名）、thinking（off / low / medium / high）、tools（工具名单）、prompt
    ///（角色说明，接在身份段之后）、budget_tokens（单次 Run 的 token 预算）。五个
    /// 字段全可缺省，缺的沿用你自己的。校验与具名预设同一套：模型必须已注册、工具
    /// 落在你的可用范围内、预算不超过你的，越界当场拒并点名。与 harness 互斥：JSON
    /// Schema 表达不了二选一（两个都是可选字段），两个都给由 execute 当场拒
    #[serde(default)]
    config: Option<HarnessConfig>,
    /// 起点上下文：fresh（默认）从零开始，只给任务书；copy 克隆你此刻的完整
    /// 上下文，适合「这项活依赖我现在已经查到的现场」——省掉重复探索，
    /// 代价是它要装下你这份历史
    #[serde(default)]
    origin: SpawnOrigin,
}

pub struct SpawnAgent {
    control: std::sync::Arc<SessionControl>,
}

#[async_trait]
impl Tool for SpawnAgent {
    fn name(&self) -> &str {
        "spawn_agent"
    }

    fn description(&self) -> &str {
        "Dispatch a sub agent to execute a task asynchronously. Returns agent_id immediately; \
        you are notified of its state changes (standby / failed / interrupted / released), and \
        it can message you at any time with send_to_main"
    }

    fn input_schema(&self) -> serde_json::Value {
        schema_for::<SpawnAgentArgs>()
    }

    fn prompt(&self) -> &str {
        "Dispatch a self-contained task to a sub agent that runs in the background with its own context.\n\
         **When to use**: parallelizable investigations (research dependencies, survey APIs, \
         read-and-summarize), or long searches that would crowd your own context.\n\
         **Prefer origin=copy when the work depends on what you already know**: a task that needs \
         the files you just read, the plan you just formed, or the diagnosis you just reached. \
         The copy inherits your full context and starts immediately instead of re-exploring; \
         it costs context window, not money (your shared prefix is cached). Keep origin=fresh \
         for genuinely independent work — a copy inherits your assumptions along with your facts.\n\
         The task description is the sub agent's ONLY input — include goal, scope, and the \
         desired output format. Pass a short `name` (2–6 words) so you and the user can tell \
         this agent apart from its siblings — it shows on the task bar and in messages, and you \
        can address the agent by that name later. Its state changes (back to standby, failed, \
        interrupted, released) arrive as notices, and it can send you progress or questions \
        with send_to_main at any time; do not ask sub agents to write extra report files.\n\
         Pass `harness` to give the sub agent one of the configured presets (model, thinking \
         level, tool list, role prompt, token budget) instead of your own settings; it has to \
         be a subset of what you have — a tool outside your range or a larger budget is refused, \
         and an unknown name comes back with the ones that do exist. Or pass `config` with the \
         same fields written inline (model, thinking, tools, prompt, budget_tokens — all \
         optional, the rest inherited from you) when no preset fits or you only need to \
         override one field; `harness` and `config` are mutually exclusive, and `config` goes \
         through the same checks.\n\
         Track it with agent_list; steer it with send_to_sub_agent; free its slot with \
         release_agent. The pool is limited — release agents you won't reuse."
    }

    fn summary(&self, _args: &serde_json::Value, result: &ToolResult) -> String {
        if result.is_error() {
            "派发子 agent 失败".into()
        } else {
            "派发子 agent".into()
        }
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let a = match parse_tool_args::<SpawnAgentArgs>(args) {
            Ok(v) => v,
            Err(e) => return ToolResult::error(e),
        };
        let ctrl = &self.control;
        // 派发归属主 agent：子 agent 的出生名单里没有 spawn（tool_allowlist），
        // 这里是那条约束能被读到的最后一道说明
        if ctx.ident.agent_id != crate::agent::sessions::MAIN_AGENT_ID {
            return ToolResult::error(
                "只有主 agent 能派发子 agent；你已经是子 agent——把任务做完，有事用 send_to_main 告诉主 agent",
            );
        }
        // 两处同形状的配置只能给一处：都给时说不清哪一份该赢，退回去让它选一个
        let harness = match (a.harness, a.config) {
            (Some(_), Some(_)) => {
                return ToolResult::error(
                    "harness 与 config 只能给一个：harness 选 wem.json 里的一份具名预设，config 当场给一份同样形状的配置",
                );
            }
            (Some(name), None) => Some(HarnessSource::Preset(name)),
            (None, Some(config)) => Some(HarnessSource::Inline(config)),
            (None, None) => None,
        };
        // 池容量与名字唯一性由造人路径（spawn_sub_agent_with）判：同一份规则只留
        // 那一处，报错还带着可释放候选清单，不在这里另写一套较短的
        // 名字标签先算好（a.name 随后被移进 spawn 调用）
        let label = a
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(|n| format!("「{n}」"));
        let dispatched = match a.origin {
            SpawnOrigin::Fresh => {
                ctrl.spawn_sub_agent(&ctx.ident.scope_id, &a.task, a.tools, a.name, harness)
                    .await
            }
            SpawnOrigin::Copy => {
                ctrl.spawn_copy_agent(&ctx.ident.scope_id, &a.task, a.tools, a.name, harness)
                    .await
            }
        };
        match dispatched {
            Ok(id) => {
                let label = label.unwrap_or_else(|| id.clone());
                ToolResult::ok(format!(
                    "Sub agent {label} dispatched: {id} (running). \
                     You will be notified when its state changes. Use agent_list to check status."
                ))
            }
            Err(e) => ToolResult::error(e),
        }
    }
}

// ─── agent_list ──────────────────────────────────────────────

/// 无参数：列全本会话的子 agent（agent 域的查询面）
#[derive(Deserialize, JsonSchema)]
struct AgentListArgs {}

pub struct AgentList {
    control: std::sync::Arc<SessionControl>,
}

#[async_trait]
impl Tool for AgentList {
    fn name(&self) -> &str {
        "agent_list"
    }

    fn description(&self) -> &str {
        "List this session's sub agents (id, name, status, task summary). Sub agents are \
         conversation partners, not tasks: continue one with send_to_sub_agent, free its \
         slot with release_agent"
    }

    fn input_schema(&self) -> serde_json::Value {
        schema_for::<AgentListArgs>()
    }

    fn prompt(&self) -> &str {
        "List the sub agents of this session with id, name, status (running / idle / \
         hibernated / cancelling) and task summary.\n\
         **When to use**: before steering or releasing a sub agent, or to see what is still \
         running. Background commands are NOT listed here — use task_list for those."
    }

    fn summary(&self, _args: &serde_json::Value, _result: &ToolResult) -> String {
        "列出子 agent".into()
    }

    async fn execute(&self, _args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        match self.control.list_agents(&ctx.ident.scope_id).await {
            Ok(agents) if agents.is_empty() => ToolResult::ok("No sub agents."),
            Ok(agents) => {
                let mut out = String::new();
                for a in agents {
                    let handle = if a.name.is_empty() {
                        a.id.clone()
                    } else {
                        format!("{} ({})", a.name, a.id)
                    };
                    let summary = if a.summary.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", crate::text::truncate_chars(&a.summary, 80))
                    };
                    // 空闲但有后台任务在跑 ≠ 真空闲：这行差别决定要不要休眠/释放它
                    let busy = if a.running_tasks > 0 {
                        format!(" · {} task(s) running", a.running_tasks)
                    } else {
                        String::new()
                    };
                    out.push_str(&format!("[{}] {handle}{summary}{busy}\n", a.status.label()));
                }
                // 池接近上限时提醒释放：名单是模型主动看的，提醒跟着它出现
                if let Ok((used, max)) = self.control.agent_pool_usage(&ctx.ident.scope_id).await
                    && max > 0
                    && used * 5 >= max * 4
                {
                    out.push_str(&format!(
                        "\n池 {used}/{max}：接近上限，先 release 掉已完成或不再需要的子 agent 再派新活。\n"
                    ));
                }
                ToolResult::ok(out.trim_end().to_string())
            }
            Err(e) => ToolResult::error(e),
        }
    }
}

// ─── fork_current ────────────────────────────────────────────

#[derive(Deserialize, JsonSchema)]
struct ForkCurrentArgs {}

pub struct ForkCurrent {
    control: std::sync::Arc<SessionControl>,
}

#[async_trait]
impl Tool for ForkCurrent {
    fn name(&self) -> &str {
        "fork_current"
    }

    fn description(&self) -> &str {
        "Fork the current task to a background sub agent (frees the foreground for new input)"
    }

    fn input_schema(&self) -> serde_json::Value {
        schema_for::<ForkCurrentArgs>()
    }

    fn prompt(&self) -> &str {
        "Fork your current work to a background sub agent and free yourself for new input.\n\
         **When to use**: the task at hand is too long, and you want to hand it off so you \
         become available again. The sub agent continues from a snapshot of your current context."
    }

    fn summary(&self, _args: &serde_json::Value, _result: &ToolResult) -> String {
        "fork 当前任务给子 agent".into()
    }

    async fn execute(&self, _args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let ctrl = &self.control;
        match ctrl.fork_current(&ctx.ident.scope_id).await {
            Ok(id) => ToolResult::ok(format!(
                "Forked to sub agent {id}. You are now free for new input."
            )),
            Err(e) => ToolResult::error(e),
        }
    }
}

// ─── stop_sub_agent（主 → 子的打断）────────────────────────────

#[derive(Deserialize, JsonSchema)]
struct StopSubAgentArgs {
    /// 目标子 agent 的 id 或派发时给的名字
    target: String,
}

pub struct StopSubAgent {
    control: std::sync::Arc<SessionControl>,
}

#[async_trait]
impl Tool for StopSubAgent {
    fn name(&self) -> &str {
        "stop_sub_agent"
    }

    fn description(&self) -> &str {
        "Stop the turn a sub agent is running right now. The agent stays in the session with \
         its context: give it new work with send_to_sub_agent, or delete it with release_agent. \
         Fails if the agent is not running"
    }

    fn input_schema(&self) -> serde_json::Value {
        schema_for::<StopSubAgentArgs>()
    }

    fn prompt(&self) -> &str {
        "Stop the turn a sub agent is running right now and put it back to idle.\n\
         **When to use**: a sub agent went the wrong way, is stuck, or is taking too long, and \
         you want to interrupt it without losing it. It stays in the pool with its context \
         intact — dispatch new work with send_to_sub_agent, or use release_agent to delete it \
         and free the slot. An interrupted turn produces no result: a notice tells you the \
         agent is back to standby. An idle or hibernated agent has nothing to stop and the call fails \
         saying so."
    }

    fn summary(&self, args: &serde_json::Value, result: &ToolResult) -> String {
        let id = args.get("target").and_then(|v| v.as_str()).unwrap_or("?");
        if result.is_error() {
            format!("打断 agent {id} 失败")
        } else {
            format!("打断 agent {id}")
        }
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let a = match parse_tool_args::<StopSubAgentArgs>(args) {
            Ok(v) => v,
            Err(e) => return ToolResult::error(e),
        };
        let ctrl = &self.control;
        match ctrl.cancel_sub_agent(&ctx.ident.scope_id, &a.target).await {
            Ok(()) => ToolResult::ok(format!(
                "Sub agent {} interrupted: its current turn is stopped and it is idle again \
                 (context kept). Send it new work with send_to_sub_agent, or free its slot \
                 with release_agent.",
                a.target
            )),
            Err(e) => ToolResult::error(e),
        }
    }
}

// ─── release_agent ───────────────────────────────────────────

#[derive(Deserialize, JsonSchema)]
struct ReleaseAgentArgs {
    /// 目标子 agent 的 id 或派发时给的名字
    agent_id: String,
}

pub struct ReleaseAgent {
    control: std::sync::Arc<SessionControl>,
}

#[async_trait]
impl Tool for ReleaseAgent {
    fn name(&self) -> &str {
        "release_agent"
    }

    fn description(&self) -> &str {
        "Permanently delete a sub agent (frees a slot in the agent pool)"
    }

    fn input_schema(&self) -> serde_json::Value {
        schema_for::<ReleaseAgentArgs>()
    }

    fn prompt(&self) -> &str {
        "Permanently delete a sub agent and free its slot in the agent pool (limited to a few slots).\n\
         **When to use**: a sub agent is no longer needed. Prefer this over letting idle agents \
         accumulate — the pool is a scarce resource, release agents you won't reuse."
    }

    fn summary(&self, args: &serde_json::Value, _result: &ToolResult) -> String {
        let id = args.get("agent_id").and_then(|v| v.as_str()).unwrap_or("?");
        format!("释放 agent {id}")
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let a = match parse_tool_args::<ReleaseAgentArgs>(args) {
            Ok(v) => v,
            Err(e) => return ToolResult::error(e),
        };
        let ctrl = &self.control;
        match ctrl
            .release_sub_agent(&ctx.ident.scope_id, &a.agent_id)
            .await
        {
            Ok(()) => ToolResult::ok(format!("Sub agent {} released.", a.agent_id)),
            Err(e) => ToolResult::error(e),
        }
    }
}

// ─── send_to_sub_agent（主 → 子）──────────────────────────────

#[derive(Deserialize, JsonSchema)]
struct SendToSubAgentArgs {
    /// 目标子 agent 的 id 或派发时给的名字
    target: String,
    /// 消息内容（目标在下一个决策边界读到，不打断当前 Step）
    message: String,
}

pub struct SendToSubAgent {
    control: std::sync::Arc<SessionControl>,
}

#[async_trait]
impl Tool for SendToSubAgent {
    fn name(&self) -> &str {
        "send_to_sub_agent"
    }

    fn description(&self) -> &str {
        "Send a message to an existing sub agent: dispatch new work, steer a running one, or wake \
         a hibernated one. The message is read at the target's next decision boundary"
    }

    fn input_schema(&self) -> serde_json::Value {
        schema_for::<SendToSubAgentArgs>()
    }

    fn prompt(&self) -> &str {
        "Send a message to an existing sub agent in this session.\n\
         **When to use**: continue a finished sub agent, steer a running one, or wake a \
         hibernated one. Use the agent id returned by spawn_agent or a name from agent_list.\n\
         The message does not interrupt the current step; it is read at the next decision boundary.\n\
         If there is no matching sub agent, the call fails and the current tool set is unchanged."
    }

    fn summary(&self, args: &serde_json::Value, _result: &ToolResult) -> String {
        let id = args.get("target").and_then(|v| v.as_str()).unwrap_or("?");
        format!("发消息给子 agent {id}")
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let a = match parse_tool_args::<SendToSubAgentArgs>(args) {
            Ok(v) => v,
            Err(e) => return ToolResult::error(e),
        };
        let ctrl = &self.control;
        match ctrl
            .send_to_sub_agent(&ctx.ident.scope_id, &a.target, &a.message)
            .await
        {
            Ok(()) => ToolResult::ok(format!("Message queued for sub agent {}.", a.target)),
            Err(e) => ToolResult::error(e),
        }
    }
}

// ─── agent_configure（主 → 子：运行中改设置）────────────────────

/// model 与 thinking 至少给一项（两项都不给由 configure_sub_agent 当场拒）；
/// 给了的才改，没给的保持原样
#[derive(Deserialize, JsonSchema)]
struct AgentConfigureArgs {
    /// 目标子 agent 的 id 或派发时给的名字
    target: String,
    /// 给它换成哪个模型：已注册的模型名，写法同模型清单（<端点>/<模型> 或裸模型名）。
    /// 不给 = 不改
    #[serde(default)]
    model: Option<String>,
    /// 给它换成哪一档思考（off / low / medium / high）。不给 = 不改。模型不支持这一档时
    /// 夹到最近的可用档，夹过的事实进名册
    #[serde(default)]
    thinking: Option<ThinkingLevel>,
}

pub struct AgentConfigure {
    control: std::sync::Arc<SessionControl>,
}

#[async_trait]
impl Tool for AgentConfigure {
    fn name(&self) -> &str {
        "agent_configure"
    }

    fn description(&self) -> &str {
        "Change the model or thinking level of one of your sub agents. Takes effect at its next \
         step: the step it is running now finishes on the old settings"
    }

    fn input_schema(&self) -> serde_json::Value {
        schema_for::<AgentConfigureArgs>()
    }

    fn prompt(&self) -> &str {
        "Change the model or thinking level of an existing sub agent in this session.\n\
         **When to use**: a sub agent is burning an expensive model on work a cheaper one can \
         finish, or the task turned out harder than expected and needs a stronger model or a \
         higher thinking level.\n\
         Address it by id or by name from agent_list (same addressing as send_to_sub_agent). Give \
         at least one of model and thinking; whichever you leave out stays as it is. Both take \
         effect at the target's next step — a step already running finishes on the old settings \
         and is not interrupted. model takes a registered model name, spelled as in the model \
         list (`<endpoint>/<model>` or a bare model name); an unregistered model or an unknown \
         target is refused by name. A thinking level the model does not support is clamped to the \
         nearest available one and shows as clamped on the roster. This tool is for sub agents \
         only: your own model and thinking level are the user's to change."
    }

    fn summary(&self, args: &serde_json::Value, result: &ToolResult) -> String {
        let id = args.get("target").and_then(|v| v.as_str()).unwrap_or("?");
        if result.is_error() {
            format!("改子 agent {id} 的设置失败")
        } else {
            format!("改子 agent {id} 的设置")
        }
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let a = match parse_tool_args::<AgentConfigureArgs>(args) {
            Ok(v) => v,
            Err(e) => return ToolResult::error(e),
        };
        // 同 spawn_agent：子 agent 的出生名单里没有这个工具（tool_allowlist），这里是那条
        // 约束能被读到的最后一道说明
        if ctx.ident.agent_id != crate::agent::sessions::MAIN_AGENT_ID {
            return ToolResult::error(
                "只有主 agent 能改子 agent 的设置；你已经是子 agent——你的模型与思考档由派发你的主 agent 决定，有事用 send_to_main 告诉它",
            );
        }
        match self
            .control
            .configure_sub_agent(&ctx.ident.scope_id, &a.target, a.model, a.thinking)
            .await
        {
            Ok(()) => ToolResult::ok(format!(
                "Sub agent {} will use the new settings from its next step; a step already \
                 running finishes unchanged. agent_list shows the model it is on.",
                a.target
            )),
            Err(e) => ToolResult::error(e),
        }
    }
}

// ─── send_to_main（子 → 主）──────────────────────────────────

#[derive(Deserialize, JsonSchema)]
struct SendToMainArgs {
    /// 给主 agent 的完整消息：提问、阶段汇报或结果报告
    message: String,
}

pub struct SendToMain {
    control: std::sync::Arc<SessionControl>,
}

#[async_trait]
impl Tool for SendToMain {
    fn name(&self) -> &str {
        crate::agent::sessions::tool_allowlist::RETURN_CHANNEL
    }

    fn description(&self) -> &str {
        "Send an asynchronous message to the main agent: a question, a progress update, or \
         your result summary. The call does not wait for a reply"
    }

    fn input_schema(&self) -> serde_json::Value {
        schema_for::<SendToMainArgs>()
    }

    fn prompt(&self) -> &str {
        "Send an asynchronous message to the main agent that dispatched you.\n\
         **When to use**: ask when genuinely blocked by ambiguity, a destructive action, or missing \
         credentials, or send interim progress or your final summary. Do not address the user directly.\n\
         The call only queues the message and does not wait for a reply. Finishing a run does not \
         require a call: the main agent is notified when your turn ends (back to standby, failed, \
         interrupted or released) and can read your summary with agent_list. If you are waiting on \
         the answer, finish the current turn after sending it; the main agent can wake you later \
         with send_to_sub_agent."
    }

    fn summary(&self, _args: &serde_json::Value, _result: &ToolResult) -> String {
        "报告主 agent".to_string()
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let a = match parse_tool_args::<SendToMainArgs>(args) {
            Ok(v) => v,
            Err(e) => return ToolResult::error(e),
        };
        if a.message.trim().is_empty() {
            return ToolResult::error("message cannot be empty");
        }
        match self
            .control
            .send_to_main(&ctx.ident.scope_id, &ctx.ident.agent_id, &a.message)
            .await
        {
            Ok(()) => ToolResult::ok("Message queued for main agent.".to_string()),
            Err(e) => ToolResult::error(e),
        }
    }
}

// ─── source_set_enabled（可选来源渐进披露）────────────────────

#[derive(Deserialize, JsonSchema)]
struct SourceSetEnabledArgs {
    /// Source id returned by source_list, for example mcp:github
    source_id: String,
    /// true exposes this optional source in the next step; false removes it
    enabled: bool,
}

pub struct SourceSetEnabled {
    control: std::sync::Arc<SessionControl>,
}

#[async_trait]
impl Tool for SourceSetEnabled {
    fn name(&self) -> &str {
        "source_set_enabled"
    }

    fn description(&self) -> &str {
        "Enable or disable an optional tool source for the current agent"
    }

    fn input_schema(&self) -> serde_json::Value {
        schema_for::<SourceSetEnabledArgs>()
    }

    fn prompt(&self) -> &str {
        "Control the optional source surface after inspecting it with source_list and source_get.\n\
         Core coding sources are always available and cannot be disabled. Enabling an optional \
         source takes effect in the next step; the current tool declaration snapshot stays fixed. \
         The tool schema budget may require disabling another optional source first."
    }

    fn summary(&self, args: &serde_json::Value, _result: &ToolResult) -> String {
        let id = args
            .get("source_id")
            .and_then(|v| v.as_str())
            .unwrap_or("?");
        let enabled = args
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        format!("{}可选来源 {id}", if enabled { "启用" } else { "禁用" })
    }

    async fn execute(&self, args: serde_json::Value, ctx: &ToolContext) -> ToolResult {
        let a = match parse_tool_args::<SourceSetEnabledArgs>(args) {
            Ok(v) => v,
            Err(e) => return ToolResult::error(e),
        };
        match self
            .control
            .set_source_enabled(
                &ctx.ident.scope_id,
                &ctx.ident.agent_id,
                &a.source_id,
                a.enabled,
            )
            .await
        {
            Ok(()) => ToolResult::ok(format!(
                "Source {} will be {} in the next step; the current step is unchanged.",
                a.source_id,
                if a.enabled { "enabled" } else { "disabled" }
            )),
            Err(e) => ToolResult::error(e),
        }
    }
}

// ─── 注册 ────────────────────────────────────────────────────

/// 会话域的 agent 工具注册（SessionRegistry 装配尾部调用；control 在构造
/// 时捕获，不经 ToolContext——工具系统对子 agent 的知识为零）
pub(crate) fn register_agent_tools(
    reg: &crate::agent::tools::ToolRegistry,
    control: std::sync::Arc<SessionControl>,
) {
    reg.register_runtime(std::sync::Arc::new(SpawnAgent {
        control: control.clone(),
    }));
    reg.register_runtime(std::sync::Arc::new(AgentList {
        control: control.clone(),
    }));
    reg.register_runtime(std::sync::Arc::new(ReleaseAgent {
        control: control.clone(),
    }));
    reg.register_runtime(std::sync::Arc::new(StopSubAgent {
        control: control.clone(),
    }));
    reg.register_runtime(std::sync::Arc::new(ForkCurrent {
        control: control.clone(),
    }));
    reg.register_runtime(std::sync::Arc::new(SendToSubAgent {
        control: control.clone(),
    }));
    reg.register_runtime(std::sync::Arc::new(AgentConfigure {
        control: control.clone(),
    }));
    reg.register_runtime(std::sync::Arc::new(SendToMain {
        control: control.clone(),
    }));
    reg.register_runtime(std::sync::Arc::new(SourceSetEnabled {
        control: control.clone(),
    }));
}

#[cfg(test)]
mod tests {
    use dashmap::DashMap;

    use super::*;

    /// 两个工具都不经 ToolContext 拿会话：看 schema、走碰到会话之前的拒绝分支，
    /// 一张空的控制面就够
    fn control() -> std::sync::Arc<SessionControl> {
        std::sync::Arc::new(SessionControl(std::sync::Arc::new(DashMap::new())))
    }

    /// 以指定身份执行一次工具。两个临时目录随作用域删除：这里只走参数与身份的拒绝
    /// 分支，不落盘
    async fn execute_as(tool: &impl Tool, agent_id: &str, args: serde_json::Value) -> ToolResult {
        let (_work_dir, _sessions_root, mut ctx) = crate::tests::test_ctx_in_temp_dir();
        ctx.ident.agent_id = agent_id.to_string();
        tool.execute(args, &ctx).await
    }

    fn field_names(schema: &serde_json::Value) -> Vec<&str> {
        let mut names: Vec<&str> = schema
            .get("properties")
            .expect("对象 schema")
            .as_object()
            .expect("properties 是对象")
            .keys()
            .map(String::as_str)
            .collect();
        names.sort_unstable();
        names
    }

    /// 不填 config = 今天的行为：config 不是必填。它是与具名预设同一个形状的内联配置，
    /// 五个字段全可选
    #[test]
    fn spawn_agent_offers_an_optional_inline_config_with_the_preset_fields() {
        let schema = SpawnAgent { control: control() }.input_schema();
        assert_eq!(
            schema["required"],
            serde_json::json!(["task"]),
            "只有 task 必填：{schema}"
        );
        let config = &schema["properties"]["config"];
        assert_eq!(
            field_names(config),
            ["budget_tokens", "model", "prompt", "thinking", "tools"],
            "形状与具名预设相同：{config}"
        );
        assert!(config.get("required").is_none(), "五个字段全可选：{config}");
        assert_eq!(
            config["properties"]["thinking"]["enum"],
            serde_json::json!(["off", "low", "medium", "high"]),
            "思考档写线上名：{config}"
        );
        assert_eq!(
            schema["properties"]["harness"]["type"],
            serde_json::json!(["string", "null"]),
            "具名预设的名字仍是可选的：{schema}"
        );
    }

    /// agent_configure 的参数面：目标必填；模型与思考档可选；思考档是四档枚举
    #[test]
    fn agent_configure_takes_a_target_and_optional_model_and_thinking() {
        let schema = AgentConfigure { control: control() }.input_schema();
        assert_eq!(schema["required"], serde_json::json!(["target"]));
        assert_eq!(
            field_names(&schema),
            ["model", "target", "thinking"],
            "{schema}"
        );
        assert_eq!(
            schema["properties"]["thinking"]["enum"],
            serde_json::json!(["off", "low", "medium", "high"])
        );
    }

    /// 具名预设与内联配置同时给：参数错当场退回，不到造人那一步
    #[tokio::test]
    async fn spawn_refuses_a_named_preset_and_an_inline_config_at_once() {
        let result = execute_as(
            &SpawnAgent { control: control() },
            crate::agent::sessions::MAIN_AGENT_ID,
            serde_json::json!({
                "task": "review",
                "harness": "reviewer",
                "config": { "model": "mock-2" }
            }),
        )
        .await;
        assert!(result.is_error(), "{result:?}");
        assert!(result.content.contains("只能给一个"), "{}", result.content);
    }

    /// 身份门：子 agent 驱动工具本体也改不了——名单拦不住的直接调用在这里拒
    #[tokio::test]
    async fn agent_configure_refuses_a_sub_agent_caller() {
        let result = execute_as(
            &AgentConfigure { control: control() },
            "sub-1",
            serde_json::json!({ "target": "worker", "model": "mock-2" }),
        )
        .await;
        assert!(result.is_error(), "{result:?}");
        assert!(
            result.content.contains("只有主 agent"),
            "{}",
            result.content
        );
    }
}
