//! task_output — 读长任务的输出，并带一眼能看懂的状态头。

use async_trait::async_trait;
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::Value;

use crate::agent::process::terminal::TerminalCleaner;
use crate::agent::tools::{
    Tool, ToolContext, ToolContextCapabilities, ToolResult, parse_tool_args, schema_for,
};

pub(crate) fn register(reg: &crate::agent::tools::tool_registry::ToolRegistry) {
    reg.register_in(
        crate::agent::tools::tool_source::ToolSource::builtin("tasks"),
        std::sync::Arc::new(TaskOutput::default()),
    );
}

/// 同一任务在运行中允许再次查看的最小间隔：完成通知自带 exit 状态与
/// 输出尾部、会自动到达，短窗口内反复查是纯轮询（提示词说了不算，
/// 守卫要兜底——实拍子 agent 每隔几秒查一次）
const OUTPUT_CHECK_MIN_INTERVAL: std::time::Duration = std::time::Duration::from_secs(10);
/// 单次调用最多读几个任务的输出：批量查省轮次，再多是一次手滑
const MAX_TASK_IDS_PER_CALL: usize = 5;

#[derive(Default)]
pub(crate) struct TaskOutput {
    /// task_id → 最近一次读输出的时刻（工具集进程内单例，任务 id 全局唯一）。
    /// 只节流「运行中」的重复查看；已结束的任务随便读（查结果没有轮询问题）
    recent_checks: std::sync::Mutex<std::collections::HashMap<String, std::time::Instant>>,
}

#[derive(Deserialize, JsonSchema)]
struct TaskOutputArgs {
    /// Task handles from task_list (1..=5): read several tasks in one call
    task_ids: Vec<String>,
    /// Skip this many chars of the stored output file (background tasks; default 0)
    #[serde(default)]
    offset: Option<usize>,
}

#[async_trait]
impl Tool for TaskOutput {
    fn name(&self) -> &str {
        "task_output"
    }

    /// 规范形状是 task_ids 数组；模型常给单数 task_id
    fn normalize_input(&self, args: &mut Value) -> Option<String> {
        let object = args.as_object_mut()?;
        if object.contains_key("task_ids") {
            return None;
        }
        let id = object.remove("task_id")?;
        object.insert("task_ids".into(), Value::Array(vec![id]));
        Some("单数 task_id 已按 task_ids[0] 处理".to_string())
    }
    fn description(&self) -> &str {
        "Read task output plus live status (running / done / failed, start time). \
         Never empty: a running task reports what it printed so far. Background command = \
         spill file (resumable via offset). Pass several ids in one call instead of one \
         call per task"
    }
    fn input_schema(&self) -> Value {
        schema_for::<TaskOutputArgs>()
    }
    fn prompt(&self) -> &str {
        "Read the output of a long-running task.\n\
         **A running task is not a reason to call this**: don't check whether it finished —\n\
         end your turn and the completion notice (exit status + output tail) wakes you.\n\
         Read while it still runs only for a concrete need: it looks hung, or you must\n\
         inspect mid-flight output to decide the next step.\n\
         Every call returns a status header ([kind] handle · status · started) followed \
         by what the task has printed so far — so one call tells you whether it is \
         still running and what it last said.\n\
         **Batch**: `task_ids` is an array (1..=5): read several tasks in ONE call, not \
         one call per task. Each id gets its own section; a missing or throttled task \
         doesn't fail the others.\n\
         **When to use**: a completion notice arrived and the tail isn't enough; \
         or you need mid-flight progress on a running task.\n\
         Background commands return the full spill file — pass `offset` to resume \
         reading large outputs.\n\
         Re-checking every few seconds just to see whether it finished is polling and \
         wastes turns.\n\
         **A finished or unknown task is over**: its completion notice already carried \
         the exit status and output tail, and nothing new will ever appear under that \
         id. Do not read it again and do not schedule a wake-up to check on it — \
         do something else or end your turn."
    }

    fn summary(&self, args: &Value, result: &ToolResult) -> String {
        let ids = args
            .get("task_ids")
            .and_then(|v| v.as_array())
            .map(|list| list.len())
            .unwrap_or(0);
        let head = args
            .get("task_ids")
            .and_then(|v| v.as_array())
            .and_then(|list| list.first())
            .and_then(|v| v.as_str())
            .unwrap_or("?");
        if result.is_error() {
            match ids {
                0 | 1 => format!("读任务 {head} 输出失败"),
                n => format!("读 {n} 个任务输出失败"),
            }
        } else {
            match ids {
                0 | 1 => format!("读任务 {head} 的输出"),
                n => format!("读 {n} 个任务的输出"),
            }
        }
    }

    async fn execute(&self, args: Value, ctx: &ToolContext) -> ToolResult {
        let a: TaskOutputArgs = match parse_tool_args(args) {
            Ok(a) => a,
            Err(e) => return ToolResult::error(e),
        };
        if a.task_ids.is_empty() {
            return ToolResult::error("Invalid args: task_ids is empty (give 1..=5 ids)");
        }
        if a.task_ids.len() > MAX_TASK_IDS_PER_CALL {
            return ToolResult::error(format!(
                "Too many task ids in one call ({}), max {MAX_TASK_IDS_PER_CALL}",
                a.task_ids.len()
            ));
        }
        // 逐个读：单个任务的失败（不存在 / 节流 / 无输出）只占自己那段，
        // 不拖垮整批（与 read_file 批量同一纪律）
        let mut sections = Vec::with_capacity(a.task_ids.len());
        let mut failures = 0usize;
        for id in &a.task_ids {
            match self.read_one(id, a.offset, ctx).await {
                Ok(section) => sections.push(section),
                Err(message) => {
                    failures += 1;
                    sections.push(message);
                }
            }
        }
        let joined = sections.join("\n\n");
        if failures == a.task_ids.len() {
            return ToolResult::soft_error(joined);
        }
        ToolResult::ok(joined)
    }
}

impl TaskOutput {
    // ─── 单个任务 ───────────────────────────────────────────────

    async fn read_one(
        &self,
        task_id: &str,
        offset: Option<usize>,
        ctx: &ToolContext,
    ) -> Result<String, String> {
        let Some(task) = ctx
            .tasks()
            .clone()
            .find_for_agent(&ctx.ident.agent_id, task_id)
        else {
            // 查不到 = 这条工作已经有过终答：不是失败。返回 Err 会被模型读成
            //「失败 → 重试」，配上 timer 就是无限空转（实拍子 agent 反复读同一个
            // 已删的 id）
            return Ok(unknown_task_note(task_id));
        };
        // 运行中节流：短期内重复查看同一任务直接拒绝。不给「过几秒再看」的建议——
        // 那是在教模型过几秒再查一次；只说完成通知会叫醒它，让它去做别的事
        if !task.status.is_terminal() && self.throttled(&task.id) {
            return Err(format!(
                "任务 {} 还在跑：完成通知会自动到达（带 exit 状态与输出尾部，\
                 那一刻你会被叫醒）。不要再查这个任务，也不要为它设定时器——\
                 去做别的事，或结束本轮等通知",
                task.id
            ));
        }
        // 统一读法：登记行自带的输出源（创建时声明），不按种类分派——
        // 本工具因此不认识任何实体的内部
        let Some(output) = &task.output else {
            return Err(format!(
                "任务 {} 没有可读输出（该类任务不产增量输出，等它的完成通知即可）",
                task.id
            ));
        };
        // 终端转义洗掉再进模型。PTY 源已边读边洗，再洗是幂等的；后台文件是原始
        // 字节，在这一步洗。offset 仍按落盘原文的字符数计
        let text = TerminalCleaner::clean(&output.read(offset).await.unwrap_or_default());
        let suffix = if task.kind.is_background_command() && offset.is_some() {
            // 落盘文件支持续读，报 offset 信息帮模型续读
            "\n\n(offset 续读)"
        } else {
            ""
        };
        // 永远带状态头：一次调用就回答「还在跑吗 / 从什么时候开始 / 最近输出了什么」。
        // 空结果是最糟的返回——模型分不清「没启动」「在编译」「卡住了」，
        // 只能反复轮询或另起一条命令。
        // 运行中报「已运行多久、最后一次输出在多久前」：光有 running 分不出
        // 「刚启动」与「静默十分钟」，后者往往在等输入或已卡死。
        // 已结束只报实际跑了多久：拿「现在减开始」算，一条结束的任务会随着
        // 查看时间一直涨，读的人以为它还在跑
        let terminal = task.status.is_terminal();
        let elapsed = human_elapsed(
            &task.started_at,
            terminal.then_some(task.updated_at.as_str()),
        );
        let silent = if terminal {
            None
        } else {
            output
                .last_output_at()
                .await
                .and_then(|at| std::time::SystemTime::now().duration_since(at).ok())
                .map(human_duration)
        };
        let clock = status_clock(terminal, elapsed.as_deref(), silent.as_deref());
        let hint = poll_hint(terminal, elapsed.as_deref());
        let body = if text.trim().is_empty() {
            match (&elapsed, &silent) {
                // 空输出 + 有时间就等于给了判断依据：刚启动 vs 静默太久
                (Some(run), Some(quiet)) => format!(
                    "（暂无输出：已运行 {run}，最后一次写出在 {quiet} 前——\
                     长时间没有新输出通常是在编译，或在等待输入）"
                ),
                _ => "（暂无输出）".to_string(),
            }
        } else {
            text
        };
        Ok(format!(
            "[{}] {} · {}{clock} · started {}\n\n{body}{suffix}{hint}",
            task.kind.display_name(),
            task.id,
            task.status.label(),
            started_display(&task.started_at),
        ))
    }

    // ─── 轮询节流 ───────────────────────────────────────────────

    /// 运行中任务的查看节流：距上次查看不足最小间隔就拒（true），
    /// 否则记录本次时刻放行。顺带清理过窗条目（表只随「有人在等的任务」
    /// 增长，天然很小，不需要上限）
    fn throttled(&self, task_id: &str) -> bool {
        let now = std::time::Instant::now();
        let mut checks = self.recent_checks.lock().unwrap_or_else(|e| e.into_inner());
        checks.retain(|_, at| now.duration_since(*at) < OUTPUT_CHECK_MIN_INTERVAL);
        if checks.contains_key(task_id) {
            return true;
        }
        checks.insert(task_id.to_string(), now);
        false
    }
}

/// 查不到任务时的答复：这一次调用本身就是终答，不给模型「再试一次」的理由
fn unknown_task_note(task_id: &str) -> String {
    format!(
        "任务 {task_id} 已结束并从列表移除。它的完成通知（带 exit 状态与输出尾部）已经发过；\
         不会再有新输出，不要再轮询这个 id。要看仍在运行的任务，用 task_list。"
    )
}

/// 跑了多久，写成人读的形式。ended_at 是 None 表示还在跑，算到现在；给了
/// 就是起止两个时刻之差（已结束的任务，时长不随查看时间继续涨）。
/// 任一时刻解析不了 = None，头部不显示
fn human_elapsed(started_at: &str, ended_at: Option<&str>) -> Option<String> {
    let started = chrono::DateTime::parse_from_rfc3339(started_at).ok()?;
    let Some(ended) = ended_at else {
        let dur = chrono::Utc::now().signed_duration_since(started.with_timezone(&chrono::Utc));
        return dur.to_std().ok().map(human_duration);
    };
    let ended = chrono::DateTime::parse_from_rfc3339(ended).ok()?;
    ended
        .signed_duration_since(started)
        .to_std()
        .ok()
        .map(human_duration)
}

/// 已结束的任务只报定下来的时长（否则时长会随查看时间一直涨）
fn status_clock(terminal: bool, elapsed: Option<&str>, silent: Option<&str>) -> String {
    let Some(run) = elapsed else {
        return silent
            .map(|quiet| format!(" · 最后输出 {quiet} 前"))
            .unwrap_or_default();
    };
    if terminal {
        return format!(" · 运行了 {run}");
    }
    match silent {
        Some(quiet) => format!(" · 已运行 {run} · 最后输出 {quiet} 前"),
        None => format!(" · 已运行 {run}"),
    }
}

/// started_at 的显示形式：存的是 UTC RFC 3339，展示转本地（带偏移）——
/// 模型看到的时间戳与 current_time 同一格式、同一时区，不再对不上
fn started_display(started_at: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(started_at)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
        })
        .unwrap_or_else(|_| started_at.to_string())
}

fn human_duration(d: std::time::Duration) -> String {
    let secs = d.as_secs();
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m{:02}s", secs / 60, secs % 60),
        _ => format!("{}h{:02}m", secs / 3600, (secs % 3600) / 60),
    }
}

/// 还在跑时附在结果末尾的一句「不必轮询」；已结束的不加。
/// 算不出已运行多久就只留「不必轮询」那半句——不编一个时长
fn poll_hint(terminal: bool, elapsed: Option<&str>) -> String {
    if terminal {
        return String::new();
    }
    match elapsed {
        Some(run) => format!(
            "\n\n任务仍在运行（已运行 {run}）。不必轮询——完成时会自动通知你，可以结束这一轮去做别的。"
        ),
        None => "\n\n不必轮询——完成时会自动通知你，可以结束这一轮去做别的。".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 单数 task_id 按 task_ids[0] 处理；已是数组则不动
    #[test]
    fn single_task_id_is_normalized_into_task_ids() {
        let tool = TaskOutput::default();
        let mut args = Value::Object(Default::default());
        args["task_id"] = Value::String("bg-1".into());
        let note = tool.normalize_input(&mut args).expect("应搬移");
        assert!(note.contains("task_ids[0]"));
        assert_eq!(args["task_ids"][0], "bg-1");
        assert!(args.get("task_id").is_none(), "旧键应被搬走");

        let mut already = serde_json::json!({"task_ids": ["bg-1"]});
        assert!(tool.normalize_input(&mut already).is_none());
    }

    #[test]
    fn output_check_is_throttled_per_task() {
        let tool = TaskOutput::default();
        assert!(!tool.throttled("t1"), "首次查看放行");
        assert!(tool.throttled("t1"), "窗口内再查被拒");
        assert!(!tool.throttled("t2"), "不同任务不受牵连");
    }

    /// 查不到的 id 是终答（Ok），不是错误：报错会被模型当成「失败 → 重试」
    #[test]
    fn an_unknown_task_id_is_a_terminal_answer_not_an_error() {
        let note = unknown_task_note("bg-9");
        assert!(note.contains("bg-9"), "{note}");
        assert!(note.contains("已结束并从列表移除"), "{note}");
        assert!(note.contains("完成通知"), "{note}");
        assert!(note.contains("不要再轮询"), "{note}");
        assert!(note.contains("task_list"), "{note}");
    }

    #[test]
    fn finished_task_reports_how_long_it_ran() {
        let ran = human_elapsed(
            "2026-11-25T12:49:18+00:00",
            Some("2026-11-25T12:50:24+00:00"),
        );
        assert_eq!(ran.as_deref(), Some("1m06s"));
        assert_eq!(status_clock(true, ran.as_deref(), None), " · 运行了 1m06s");
    }

    /// 还在跑的任务：已运行多久，加上最后一次输出在多久前
    #[test]
    fn running_task_reports_elapsed_and_last_output() {
        assert_eq!(
            status_clock(false, Some("2m"), Some("30s")),
            " · 已运行 2m · 最后输出 30s 前"
        );
        assert_eq!(status_clock(false, Some("2m"), None), " · 已运行 2m");
    }

    /// 还在跑的任务：末尾带「已运行多久 + 不必轮询」；已结束的不带——那时没有轮询的理由
    #[test]
    fn only_a_running_task_gets_the_do_not_poll_hint() {
        let running = poll_hint(false, Some("42s"));
        assert!(running.contains("已运行 42s"), "{running}");
        assert!(running.contains("不必轮询"), "{running}");

        assert_eq!(poll_hint(true, Some("42s")), "", "已结束不加提示");

        let unknown = poll_hint(false, None);
        assert!(unknown.contains("不必轮询"), "{unknown}");
        assert!(
            !unknown.contains("已运行"),
            "算不出时长就不写那半句: {unknown}"
        );
    }
}
