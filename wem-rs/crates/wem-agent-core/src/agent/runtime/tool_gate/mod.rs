//! 工具执行门 — 一次工具调用的唯一入口。
//!
//! 循环只经 ToolGate 交一批调用、拿回每条一个结果；认识 AgentToolSet /
//! Clearance / ToolContext / PermissionEngine 的只有这里。它是轮级对象——
//! 取消令牌与编辑快照点一轮一份，由起循环的地方按轮构造。
//!
//! 一次调用固定走四步，入口只有 ToolGate::run 一个：
//!
//! 1 判定 — judge_calls + apply_pre_hooks：参数解析与语义校验 → 抽能力事实
//!   （文件路径 / 命令）→ PermissionEngine 判决 → 并入 PreToolUse 钩子的结论。
//!   放行时由权限引擎签发 Clearance（放行凭据）。
//! 2 调度 — run_calls：一批调用全部进并行池（上限 MAX_TOOL_CONCURRENCY），同批
//!   内声明同一路径的那些按声明顺序串行——要用户点头的也在同一条链上；审批一次
//!   只问一个（窗口 120s，取消 / 超时 / 断线一律按拒绝）。
//! 3 执行 — run_cleared：唯一调用工具本体的地方——panic 隔离、PostToolUse 钩子、
//!   超大结果落盘、界面摘要都在这里收口。
//! 4 审计 — record_audits：每个调用一条结构化日志（会话、工具、来源 agent、放没
//!   放行、耗时、本次声明触碰的路径与命令）。落点是日志而不是事件流：客户端界面
//!   不需要它，线上形状因此不动。
//!
//! 不变量：执行必须先拿到 Clearance。它是执行上下文（ToolContext）的构造前提，
//! 而 Clearance 的构造函数只在权限域里可见——绕过本模块跑工具，编译不过。
//! 工具本体（Tool trait）只在 crate 内可见：crate 外拿到的只是注册表与规格，
//! 连调 execute 的名字都没有；crate 内靠 Clearance 兜。行为面由 tests 的
//! denied_calls_never_reach_the_tool_body 钉住。
//!
//! 名字纠错（别名、编辑距离、最近邻建议）在业务侧（wem-agent 的 tools::suggestion）：
//! 内核只报「工具名不存在」，不猜模型想写什么。

mod ask;
mod cleared_call;
mod gate;
mod judge;
mod outcome;
mod run;
mod schedule;

pub(crate) use gate::ToolGate;
pub(crate) use outcome::ToolCallOutcome;
