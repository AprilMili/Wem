//! Slash 命令分派
//!
//! 所有方法都是 impl App 的扩展。通过子 struct 访问字段。

use crate::app::root::agent_comm::Outgoing;
use crate::app::{App, ChatEntry};

/// 一条内置命令：名称 + 一行描述。命令的「执行」归各客户端（/sessions 是界面行为、
/// /compact 是一次 RPC），这份表只供补全与帮助用。它不再出线：终端是唯一读它的地方，
/// 所以住在界面这一层，不占协议层
pub struct SlashCommand {
    pub name: &'static str,
    pub desc: &'static str,
}

/// 内置命令全集（增删只改这里）
pub const COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        name: "/help",
        desc: "Show commands & keys",
    },
    SlashCommand {
        name: "/quit",
        desc: "Exit",
    },
    SlashCommand {
        name: "/exit",
        desc: "Exit",
    },
    SlashCommand {
        name: "/clear",
        desc: "Clear conversation",
    },
    SlashCommand {
        name: "/new",
        desc: "Start a new session",
    },
    SlashCommand {
        name: "/sessions",
        desc: "Back to session list",
    },
    SlashCommand {
        name: "/model",
        desc: "Switch model; /model default = global",
    },
    SlashCommand {
        name: "/config",
        desc: "Model settings",
    },
    SlashCommand {
        name: "/theme",
        desc: "Show / switch color theme",
    },
    SlashCommand {
        name: "/cost",
        desc: "Show token usage",
    },
    SlashCommand {
        name: "/stats",
        desc: "Show agent run stats",
    },
    SlashCommand {
        name: "/status",
        desc: "Session status summary",
    },
    SlashCommand {
        name: "/context",
        desc: "Inspect next-step context",
    },
    SlashCommand {
        name: "/compact",
        desc: "Compact context now",
    },
    SlashCommand {
        name: "/permissions",
        desc: "Show permission rules",
    },
    SlashCommand {
        name: "/rewind",
        desc: "Rewind conversation and bound edits",
    },
    SlashCommand {
        name: "/search",
        desc: "Search this session's history",
    },
    SlashCommand {
        name: "/diff",
        desc: "Show working-dir changes",
    },
    SlashCommand {
        name: "/init",
        desc: "Generate AGENTS.md for this folder",
    },
    SlashCommand {
        name: "/history",
        desc: "Show entry count",
    },
    SlashCommand {
        name: "/tasks",
        desc: "Show running & recently finished tasks",
    },
];

/// 补全候选（内置 + 自定义统一后的展示单元）
pub struct CmdCandidate {
    pub name: String,
    pub desc: String,
    /// 历史使用次数（排序用，不渲染）
    pub uses: u64,
}

impl App {
    /// 命令补全候选（内置 + 自定义合并；按使用频率降序——常用命令浮在
    /// 最前，没记过的保持表序；刷新在按键侧 refresh_custom_commands）
    pub fn cmd_candidates(&self) -> Vec<CmdCandidate> {
        // 运行中也给候选：回车对「/」开头一律执行命令（见 submit_input），
        // 不该出现「命令能执行、却看不见候选」——这里若卡 Idle 判断，
        // running 时敲 / 就没有任何补全
        if !self.input.text.starts_with('/') {
            return Vec::new();
        }
        if self.input.text.contains(' ') {
            return Vec::new();
        }
        let prefix = self.input.text.as_str();
        let mut cands: Vec<CmdCandidate> = COMMANDS
            .iter()
            .map(|c| (c.name, c.desc))
            .chain(
                self.custom_commands
                    .iter()
                    .map(|c| (c.name.as_str(), c.desc.as_str())),
            )
            .filter(|(n, _)| n.starts_with(prefix))
            .map(|(n, d)| CmdCandidate {
                name: n.to_string(),
                desc: d.to_string(),
                uses: 0,
            })
            .collect();
        for c in &mut cands {
            c.uses = self.command_stats.get(&c.name).copied().unwrap_or(0);
        }
        // 常用优先（降序）；Rust 的 sort_by_key 是稳定排序，次数相同保持原表序
        cands.sort_by_key(|c| std::cmp::Reverse(c.uses));
        cands
    }

    /// 记录命令使用（计数 +1 并落盘 tui-state.json，驱动补全排序）
    fn record_command_use(&mut self, cmd: &str) {
        let Some(name) = cmd.split_whitespace().next() else {
            return;
        };
        *self.command_stats.entry(name.to_string()).or_insert(0) += 1;
        self.save_state();
    }

    /// 自定义命令刷新（命令输入期间每次按键检查；mtime 签名一致时零读盘，
    /// 改完命令文件下一次按键即生效）
    pub(crate) fn refresh_custom_commands(&mut self) {
        let mut sig: Vec<(std::path::PathBuf, Option<std::time::SystemTime>)> = Vec::new();
        for dir in custom_command_dirs(&self.env.working_dir) {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if path.extension().is_some_and(|e| e == "md") {
                        let mtime = entry.metadata().and_then(|m| m.modified()).ok();
                        sig.push((path, mtime));
                    }
                }
            }
        }
        if sig == self.custom_cmds_sig {
            return;
        }
        self.custom_cmds_sig = sig;
        self.custom_commands = load_custom_commands(&self.env.working_dir);
    }

    /// Tab 补全：单候选直接补全；多候选补全到当前选中项
    pub(crate) fn complete_command(&mut self) {
        let cands: Vec<String> = self
            .cmd_candidates()
            .iter()
            .map(|c| c.name.clone())
            .collect();
        match cands.len() {
            0 => {}
            1 => {
                self.input.text = format!("{} ", cands[0]);
                self.input.cursor = self.input.text.len();
            }
            _ => {
                let chosen = cands[self.input.cmd_selected.min(cands.len() - 1)].clone();
                if self.input.text.trim() != chosen {
                    self.input.text = format!("{} ", chosen);
                    self.input.cursor = self.input.text.len();
                }
            }
        }
    }

    pub(crate) fn move_cmd_selection(&mut self, up: bool) {
        let n = self.cmd_candidates().len();
        if n == 0 {
            return;
        }
        self.input.cmd_selected = if up {
            self.input.cmd_selected.saturating_sub(1)
        } else {
            (self.input.cmd_selected + 1).min(n - 1)
        };
    }

    pub(crate) fn handle_slash_command(&mut self, cmd: &str) {
        // 「未落定不许换会话」的守卫下沉到各分支自己：一张手写名单 +
        // 一处 pre-check 的话，新增改历史的命令漏改名单就能绕过守卫（数据丢失级）
        self.record_command_use(cmd);
        match cmd {
            "/quit" | "/exit" => self.running = false,
            // /help 与 ? 键共用帮助浮层（按键速查 + 命令列表）
            "/help" => self.open_help_overlay(),
            "/clear" => {
                if self.refuse_session_change() {
                    return;
                }
                // 本地先清（界面即时响应），服务端清空由 tick 发 RPC——两边都清
                // 才算真的清空：只清本地会让「界面空了、恢复后又全回来」，服务端
                // 不清则这一轮请求还带着旧历史
                self.main.chat.clear();
                self.main.scroll.auto_follow = true;
                self.request_clear_session();
            }
            "/new" => {
                if self.refuse_session_change() {
                    return;
                }
                self.request_new_session();
            }
            "/sessions" => {
                if self.refuse_session_change() {
                    return;
                }
                self.return_to_landing();
            }
            // 无参弹模型选择浮层（↑↓ 选、Enter 切换）
            "/model" => self.open_model_picker(),
            // 把当前会话模型写为全局默认（wem.json [agent].model）——
            // /model 是会话级覆盖，这条才是「一次设置，所有新会话都用它」
            "/model default" => self.request_default_model(),
            // 模型配置表单（懒打开：tick 异步拉 agent.config.read）
            "/config" => self.request_open_config_form(),
            cmd if cmd.starts_with("/model ") => {
                let name = arg_of(cmd, "/model ").trim().to_string();
                if name.is_empty() {
                    let models: Vec<String> = self
                        .agent
                        .models
                        .iter()
                        .map(|entry| entry.model.clone())
                        .collect();
                    // 回显点名目标：观察子 agent 时 /model 只作用于它，读到
                    // 的却是一个光秃秃的模型名容易以为改的是会话模型
                    let target = match &self.units.observe {
                        crate::app::ObserveTarget::Sub(id) => {
                            format!("子 agent {}", self.units.agent_label(id))
                        }
                        _ => "主 agent".to_string(),
                    };
                    let current = self.viewpoint_model().unwrap_or_else(|| "…".to_string());
                    self.main.chat.push_entry(ChatEntry::SystemInfo {
                        text: format!(
                            "{target} 的模型: {current}\n可用: {}\n设为全局默认（新会话生效）：/model default",
                            models.join(", ")
                        ),
                    });
                } else {
                    match self.resolve_model_selection(&name) {
                        Ok(entry) => self.request_session_model(entry, None),
                        Err(error) => self.main.chat.push_entry(ChatEntry::Error { text: error }),
                    }
                }
            }
            "/theme" => {
                let names = crate::ui::base::theme::Theme::names();
                let current = crate::ui::base::theme::current_name();
                let list: Vec<String> = names
                    .iter()
                    .map(|n| {
                        if *n == current {
                            format!("● {n}")
                        } else {
                            format!("  {n}")
                        }
                    })
                    .collect();
                self.main.chat.push_entry(ChatEntry::SystemInfo {
                    text: format!(
                        "Theme: {current}\n切换（/theme <名称>）:\n{}",
                        list.join("\n")
                    ),
                });
            }
            cmd if cmd.starts_with("/theme ") => {
                let name = arg_of(cmd, "/theme ").trim().to_string();
                // 名字先对内置表校验：未命中报错并保持当前，不静默回退 fresh
                // 再回显「已切换」。
                // 成功才落偏好。
                // 退出时写回 tui-state，否则下次启动被打回旧主题
                if !crate::ui::base::theme::Theme::names().contains(&name.as_str()) {
                    self.main.chat.push_entry(ChatEntry::SystemInfo {
                        text: format!(
                            "未知主题「{name}」，可选：{}",
                            crate::ui::base::theme::Theme::names().join(" / ")
                        ),
                    });
                } else {
                    crate::ui::base::theme::set(crate::ui::base::theme::Theme::from_name(&name));
                    let applied = crate::ui::base::theme::current_name();
                    self.env.theme_name = applied.clone();
                    self.save_state();
                    self.main.chat.push_entry(ChatEntry::SystemInfo {
                        text: format!("配色已切换 → {applied}"),
                    });
                }
            }
            "/cost" => {
                let last_report = match self.env.last_usage_report {
                    Some(r) => format!(
                        "\n上一轮上报 — 输入 {}（缓存 {}）· 输出 {}",
                        r.input, r.cached, r.output
                    ),
                    None => String::new(),
                };
                self.main.chat.push_entry(ChatEntry::SystemInfo {
                    text: format!(
                        "Tokens — 输入 {} · 输出 {}{last_report}",
                        self.env.total_input_tokens, self.env.total_output_tokens
                    ),
                });
            }
            "/history" => {
                self.main.chat.push_entry(ChatEntry::SystemInfo {
                    text: format!("{} entries", self.main.chat.entries.len()),
                });
            }
            "/tasks" => self.show_recent_tasks(),
            "/stats" => self.request_stats(),
            "/context" => self.request_context(),
            "/status" => {
                // 会话状态汇总（数据全在 env：模型/上下文/token/git，纯同步展示）
                // 占用率与状态栏芯片同源（EnvInfo::context_percent），不各算一遍
                let ctx = if let Some(pct) = self.env.context_percent() {
                    let compact_tag = match self.env.compact {
                        wem_protocol::wire::agent::context::CompactStatus::Running => {
                            "（后台压缩中）"
                        }
                        wem_protocol::wire::agent::context::CompactStatus::Pending => {
                            "（压缩待应用）"
                        }
                        wem_protocol::wire::agent::context::CompactStatus::Idle => "",
                    };
                    format!(
                        "{} / {} ({}%){}",
                        self.env.context_used, self.env.context_max, pct, compact_tag
                    )
                } else {
                    "-".to_string()
                };
                // 当前视角的思考档位与来源：主视图是主 agent 的名册行，观察子
                // agent 时是它自己的那一行（与模型行、自检段同一条视角规则）。
                // 名册还没到就是还没有数据，显示占位符，不编一个 off
                let thinking = self
                    .viewpoint_thinking()
                    .map(|state| state.describe())
                    .unwrap_or_else(|| "-".to_string());
                let branch = self.env.git_branch.clone().unwrap_or_else(|| "-".into());
                // 缓存命中率（累计命中 / 累计输入）：命中率是省钱信号，
                // 与状态栏的 cache 芯片同源。输入总数上一行 tokens 已给过，
                // 这里只补命中量，不重复
                let cache = match self.env.cache_hit_percent() {
                    Some(pct) => {
                        format!("{pct}%（命中 {}）", self.env.total_cached_input_tokens)
                    }
                    None => "-".to_string(),
                };
                // 按来源分账：「上下文被什么吃掉了」（降序，占比 ≥1% 才显示）
                let breakdown = if self.env.by_kind.is_empty() {
                    String::new()
                } else {
                    let total = self.env.by_kind.iter().map(|(_, v)| v).sum::<u32>().max(1);
                    let parts: Vec<String> = self
                        .env
                        .by_kind
                        .iter()
                        .filter(|(_, v)| *v * 100 / total >= 1)
                        .map(|(s, v)| format!("{} {}", s, v))
                        .collect();
                    format!("\nbreakdown  {}", parts.join(" · "))
                };
                // 单次上报的账：累计值回答「会话花了多少」，这一行回答
                // 「这一轮花了多少、缓存省了多少」——降本优化要的是后者
                let last_usage_report = match self.env.last_usage_report {
                    Some(r) => format!(
                        "\nreport   in {} (cache {}) · out {}",
                        r.input, r.cached, r.output
                    ),
                    None => String::new(),
                };
                // 装配自检：主视图列主 agent 的发现，观察子 agent 时列它自己的
                //（任务视图不跑模型，口径同主视图）。没有发现就说「通过」——
                // 留白分不清「都过了」和「没算」
                let findings = match &self.units.observe {
                    crate::app::ObserveTarget::Sub(_) => self
                        .units
                        .observed_sub_entry()
                        .map(|entry| entry.readiness.as_slice())
                        .unwrap_or_default(),
                    _ => self
                        .units
                        .roster
                        .as_ref()
                        .map(|roster| roster.main_agent.readiness.as_slice())
                        .unwrap_or_default(),
                };
                let readiness = if findings.is_empty() {
                    "自检通过".to_string()
                } else {
                    let rows: Vec<String> = findings
                        .iter()
                        .map(|finding| {
                            format!("  {}", crate::ui::shell::units::readiness_line(finding).0)
                        })
                        .collect();
                    format!("自检\n{}", rows.join("\n"))
                };
                self.main.chat.push_entry(ChatEntry::SystemInfo {
                    text: format!(
                        "folder  {}
session     {}
model    {}
thinking {}
context  {}
tokens   in {} · out {}
cache    {}
git      {} · {} dirty
entries  {}{}{}
{readiness}",
                        self.env.folder_name.clone(),
                        self.agent.session_id,
                        self.env.model,
                        thinking,
                        ctx,
                        self.env.total_input_tokens,
                        self.env.total_output_tokens,
                        cache,
                        branch,
                        self.env.git_dirty_files,
                        self.main.chat.entries.len(),
                        breakdown,
                        last_usage_report,
                    ),
                });
            }
            "/compact" => self.request_compact(),
            "/permissions" => self.request_permissions(),
            "/rewind" => {
                if self.refuse_session_change() {
                    return;
                }
                self.request_rewind_picker();
            }
            _ if cmd.starts_with("/search ") => {
                let query = arg_of(cmd, "/search ").trim().to_string();
                if !query.is_empty() {
                    self.request_search(query);
                }
            }
            "/search" => {
                self.main.chat.push_entry(ChatEntry::SystemInfo {
                    text: "用法：/search <关键词>（在本会话历史里检索）".into(),
                });
            }
            "/diff" => self.request_diff(),
            "/init" => {
                // 学 Claude Code /init：让 agent 分析文件夹生成 AGENTS.md（走普通消息链路，
                // 工具/权限/上下文全套享受；已存在则先读再改进）
                self.request_outgoing(Outgoing::for_main(
                    "Analyze this codebase and create an AGENTS.md file at the working directory root. \
                     It should briefly cover: (1) build and test commands, (2) architecture overview \
                     (key modules and how they connect), (3) code conventions worth following. \
                     If AGENTS.md already exists, read it first and improve it in place. \
                     Keep it under 60 lines — concise, factual, no filler."
                        .into(),
                ));
            }
            _ => {
                // 自定义斜杠命令（.wem/commands/*.md）：模板展开 $ARGUMENTS 后走消息链路
                if let Some(text) = self.try_custom_command(cmd) {
                    self.main
                        .chat
                        .push_entry(ChatEntry::UserMessage { text: text.clone() });
                    self.input.history.push(text.clone());
                    self.input.history_index = 0;
                    self.phase = crate::app::AppPhase::Thinking;
                    self.main.chat.streaming_text.clear();
                    self.main.chat.streaming_thinking.clear();
                    self.main.scroll.auto_follow = true;
                    self.request_outgoing(Outgoing::for_main(text));
                } else {
                    self.main.chat.push_entry(ChatEntry::Error {
                        text: format!("未知命令：{cmd}"),
                    });
                }
            }
        }
    }

    /// cmd 形如 "/foo bar baz"；与内置命令互斥——命中即不落内置 Unknown 分支
    fn try_custom_command(&self, cmd: &str) -> Option<String> {
        let (name, args) = match cmd.split_once(' ') {
            Some((n, rest)) => (n, rest.trim()),
            None => (cmd, ""),
        };
        let custom = self.custom_commands.iter().find(|c| c.name == name)?;
        Some(custom.template.replace("$ARGUMENTS", args))
    }

    /// /tasks：名册里的任务清单（在跑的 + 最近完成的）。底部条只留在跑的那几条，
    /// 终态从这里查：状态词、退出码、耗时、命令
    fn show_recent_tasks(&mut self) {
        let Some(roster) = self.units.roster.as_ref() else {
            self.main.chat.push_entry(ChatEntry::SystemInfo {
                text: "还没有名册（会话尚未订阅）".into(),
            });
            return;
        };
        if roster.tasks.is_empty() {
            self.main.chat.push_entry(ChatEntry::SystemInfo {
                text: "没有任务".into(),
            });
            return;
        }
        let rows: Vec<String> = roster
            .tasks
            .iter()
            .map(|e| {
                let word = crate::ui::shell::units::status_word(e.status);
                let exit = crate::ui::shell::units::status_detail(e.exit_code);
                format!("{word}{exit} · {}{}", task_duration(e), e.summary)
            })
            .collect();
        self.main.chat.push_entry(ChatEntry::SystemInfo {
            text: format!(
                "任务 {} 条（在跑 + 最近完成）:\n{}",
                rows.len(),
                rows.join("\n")
            ),
        });
    }
}

/// 任务耗时（「12s · 」；两个时间戳都解析得出才给——渲染不拿本机时钟量，
/// 时间戳缺一个就只报状态不报耗时）
fn task_duration(e: &wem_protocol::wire::agent::session::RosterEntryView) -> String {
    let parse = |s: &str| chrono::DateTime::parse_from_rfc3339(s).ok();
    let (Some(start), Some(end)) = (
        e.started_at.as_deref().and_then(parse),
        e.finished_at.as_deref().and_then(parse),
    ) else {
        return String::new();
    };
    let secs = end.signed_duration_since(start).num_seconds().max(0) as u64;
    format!(
        "{} · ",
        crate::ui::base::text::fmt_elapsed(std::time::Duration::from_secs(secs))
    )
}

/// 带参数命令的参数部分。调用点的 match 守卫已判过同一个前缀字面量，所以这里
/// 一定有词：用 strip_prefix 取而不是 cmd[7..] 那种把前缀长度写死在调用点的
/// 字节偏移（前缀一改就静默切到错位置，中文参数还可能切在多字节字符中间）
fn arg_of<'a>(cmd: &'a str, prefix: &str) -> &'a str {
    // 无前缀时退化成空参数（守卫保证不会走到），不 panic
    cmd.strip_prefix(prefix).unwrap_or_default()
}

// ─── 自定义命令（.wem/commands）───────────────────────────────

/// 自定义斜杠命令（markdown 文件：可选 frontmatter + 模板正文）
pub struct CustomCommand {
    pub name: String,
    pub desc: String,
    pub template: String,
}

/// 自定义命令目录：文件夹级 + 用户级（同名时文件夹级优先——离任务更近的定义赢）。
/// 文件夹级目录基于会话工作目录（-C 换文件夹时跟着走，不认进程 cwd）；
/// 用户级走 paths::data_root（认 WEM_DATA_ROOT 与 dev 根，不手拼 ~/.wem）
fn custom_command_dirs(working_dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    vec![
        working_dir.join(".wem").join("commands"),
        wem_layout::data_root().join("commands"),
    ]
}

/// 解析一个命令文件：frontmatter（description / argument-hint）+ 正文模板。
/// name = 文件名去扩展；正文空返回 None（空模板命令无意义）。
fn parse_custom_command(path: &std::path::Path) -> Option<CustomCommand> {
    let raw = std::fs::read_to_string(path).ok()?;
    // Windows 编辑器默认 CRLF：统一 LF，否则 frontmatter 首行 "---\r\n" 匹配不上，
    // 整块 frontmatter 会被当正文发给模型
    let raw = raw.replace("\r\n", "\n");
    let name = path.file_stem()?.to_string_lossy().into_owned();
    let (front, body) = match raw.strip_prefix("---\n") {
        Some(rest) => match rest.find("\n---") {
            Some(end) => (
                &rest[..end],
                rest[end + 4..].trim_start_matches('\n').to_string(),
            ),
            None => ("", raw.clone()),
        },
        None => ("", raw.clone()),
    };
    if body.trim().is_empty() {
        return None;
    }
    // frontmatter 只支持单行 key: value（description / argument-hint 两个键够用，
    // 不引 yaml 依赖）
    let mut desc = String::new();
    for line in front.lines() {
        if let Some(v) = line.strip_prefix("description:") {
            desc = v.trim().to_string();
        }
    }
    Some(CustomCommand {
        name: format!("/{name}"),
        desc,
        template: body,
    })
}

/// 读全部自定义命令（文件夹级覆盖用户级同名；目录不存在 = 空贡献）。
/// working_dir = 会话工作目录（文件夹级命令的锚点）
pub fn load_custom_commands(working_dir: &std::path::Path) -> Vec<CustomCommand> {
    let mut out: Vec<CustomCommand> = Vec::new();
    for dir in custom_command_dirs(working_dir).into_iter().rev() {
        // 用户级先入列（rev 后文件夹级后入，同名列内去重保留后者 = 文件夹级优先）
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "md")
                && let Some(cmd) = parse_custom_command(&path)
            {
                out.retain(|c| c.name != cmd.name);
                out.push(cmd);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use wem_protocol::wire::agent::config::{ThinkingLevelView, ThinkingSourceView};
    use wem_protocol::wire::agent::session::{RosterStatus, SessionRosterView};

    /// 最近一条系统提示的文本：/status、/cost、/tasks 这类纯文本回执都走它
    fn system_text(app: &crate::app::App) -> String {
        use crate::app::ChatEntry;
        app.main
            .chat
            .entries
            .iter()
            .rev()
            .find_map(|entry| match entry {
                ChatEntry::SystemInfo { text } => Some(text.clone()),
                _ => None,
            })
            .expect("应推入一条系统信息")
    }

    /// 名册里的主 agent 行：思考档位三件事实由参数给（/status 读它）
    fn roster_with_thinking(
        thinking: ThinkingLevelView,
        source: ThinkingSourceView,
        levels: Vec<ThinkingLevelView>,
    ) -> SessionRosterView {
        let mut main = crate::tests::roster_entry("main", RosterStatus::Idle);
        main.thinking = thinking;
        main.thinking_source = source;
        main.thinking_levels = levels;
        SessionRosterView {
            main_agent: main,
            sub_agents: Vec::new(),
            tasks: Vec::new(),
        }
    }

    /// 运行中敲 / 也要给候选：回车对「/」开头一律执行命令（见 submit_input），
    /// 候选缺席就成了「看不见菜单的盲执行」
    #[tokio::test]
    async fn completion_lists_commands_while_running() {
        let mut app = crate::tests::test_app().await;
        app.phase = crate::app::AppPhase::Streaming;
        app.input.text = "/mo".into();
        app.input.cursor = app.input.text.len();
        let cands = app.cmd_candidates();
        assert!(!cands.is_empty(), "运行中也应有命令候选");
        assert!(
            cands.iter().any(|c| c.name.starts_with("/mo")),
            "按前缀过滤: {:?}",
            cands.iter().map(|c| c.name.as_str()).collect::<Vec<_>>()
        );
    }

    #[test]
    fn parse_frontmatter_and_body() {
        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        let p = dir.path().join("review.md");
        std::fs::write(&p, "---\ndescription: 审查改动\n---\n请审查 $ARGUMENTS").unwrap();
        let c = parse_custom_command(&p).unwrap();
        assert_eq!(c.name, "/review");
        assert_eq!(c.desc, "审查改动");
        assert_eq!(c.template, "请审查 $ARGUMENTS");

        // 无 frontmatter
        std::fs::write(&p, "直接正文").unwrap();
        let c = parse_custom_command(&p).unwrap();
        assert_eq!(c.desc, "");
        assert_eq!(c.template, "直接正文");

        // CRLF 行尾（Windows 编辑器默认）：frontmatter 照常识别，正文不带 \r
        std::fs::write(
            &p,
            "---\r\ndescription: 审查改动\r\n---\r\n请审查 $ARGUMENTS",
        )
        .unwrap();
        let c = parse_custom_command(&p).unwrap();
        assert_eq!(c.desc, "审查改动");
        assert_eq!(c.template, "请审查 $ARGUMENTS");

        // 空正文：不成为命令
        std::fs::write(&p, "---\ndescription: x\n---\n").unwrap();
        assert!(parse_custom_command(&p).is_none());
    }

    /// /model 两条语义分流：/model <名> 切当前会话；/model default 设为
    /// 全局默认（写 wem.json），二者不串
    #[tokio::test]
    async fn model_command_routes_session_vs_global() {
        use crate::app::async_ops::BackendCommand;

        let mut app = crate::tests::test_app().await;
        app.handle_slash_command("/model test");
        assert!(
            matches!(
                app.drain_backend_commands().pop().map(|command| command.command),
                Some(BackendCommand::SetModel { model, .. }) if model == "test/test"
            ),
            "裸模型名也认，发回匹配到的清单条目"
        );

        app.handle_slash_command("/model default");
        assert!(
            matches!(
                app.drain_backend_commands()
                    .pop()
                    .map(|command| command.command),
                Some(BackendCommand::SetDefaultModel { .. })
            ),
            "设默认应提交全局配置命令"
        );
    }

    /// 同名模型声明在两个端点上：/model 写全名就切那一家；只写裸名分不清是哪
    /// 一家，点明候选让人写全名，不悄悄挑第一家
    #[tokio::test]
    async fn model_command_asks_for_the_full_name_when_two_endpoints_share_a_model() {
        use crate::app::async_ops::BackendCommand;

        let mut app = crate::tests::test_app().await;
        app.agent.models = vec![
            crate::tests::model_entry(
                "gateway/deepseek-v4",
                ThinkingLevelView::Medium,
                &[
                    ThinkingLevelView::Off,
                    ThinkingLevelView::Medium,
                    ThinkingLevelView::High,
                ],
            ),
            crate::tests::model_entry(
                "official/deepseek-v4",
                ThinkingLevelView::Medium,
                &[
                    ThinkingLevelView::Off,
                    ThinkingLevelView::Medium,
                    ThinkingLevelView::High,
                ],
            ),
        ];
        app.drain_backend_commands();

        app.handle_slash_command("/model deepseek-v4");
        assert!(
            app.drain_backend_commands().is_empty(),
            "歧义裸名一条命令都不发"
        );
        assert!(
            app.main.chat.entries.iter().any(|e| matches!(
                e,
                ChatEntry::Error { text }
                    if text.contains("多个端点声明")
                        && text.contains("gateway/deepseek-v4")
                        && text.contains("official/deepseek-v4")
            )),
            "报错要点名两家候选"
        );

        app.handle_slash_command("/model official/deepseek-v4");
        assert!(
            matches!(
                app.drain_backend_commands().pop().map(|command| command.command),
                Some(BackendCommand::SetModel { model, .. }) if model == "official/deepseek-v4"
            ),
            "写全名就切到那一家，发回的是带端点前缀的选择串"
        );
    }

    /// 带参数命令的参数取法与「前缀长度」脱钩：参数是中文（多字节）也整段取到，
    /// 不依赖 cmd[7..] 这类把 "/model ".len() 写死的偏移
    #[tokio::test]
    async fn command_args_survive_multibyte_prefixes() {
        use crate::app::async_ops::BackendCommand;

        assert_eq!(arg_of("/model gpt-4o", "/model "), "gpt-4o");
        assert_eq!(arg_of("/search 关键词", "/search "), "关键词");

        let mut app = crate::tests::test_app().await;
        app.handle_slash_command("/search 关键词");
        assert!(
            matches!(
                app.drain_backend_commands().pop().map(|command| command.command),
                Some(BackendCommand::Search { query, .. }) if query == "关键词"
            ),
            "中文关键词应原样传给检索命令"
        );
    }

    /// /status 与 /cost 的单次上报账：能看到「上一轮花了多少、缓存省了多少」
    #[tokio::test]
    async fn cost_and_status_show_last_usage_report() {
        let mut app = crate::tests::test_app().await;
        // 还没有上报：不显示这一行
        app.handle_slash_command("/status");
        assert!(
            !system_text(&app).contains("report"),
            "无上报时不显示单次账"
        );

        app.env.record_usage_report(12_345, 10_000, 678);
        app.handle_slash_command("/status");
        assert!(
            system_text(&app).contains("report   in 12345 (cache 10000) · out 678"),
            "/status 应显示上一轮上报: {}",
            system_text(&app)
        );
        app.handle_slash_command("/cost");
        assert!(
            system_text(&app).contains("上一轮上报 — 输入 12345（缓存 10000）· 输出 678"),
            "/cost 应显示上一轮上报: {}",
            system_text(&app)
        );
    }

    /// /status 的上下文占用率与状态栏芯片同源（EnvInfo::context_percent）：
    /// 窗口未知显示「-」，否则就是这一处算出来的百分比
    #[tokio::test]
    async fn status_shares_the_single_context_percent() {
        let mut app = crate::tests::test_app().await;
        app.env.context_max = 0;
        app.handle_slash_command("/status");
        assert!(
            system_text(&app).contains("context  -"),
            "窗口未知时显示占位符"
        );

        app.env.context_used = 50_000;
        app.env.context_max = 200_000;
        app.handle_slash_command("/status");
        assert!(
            system_text(&app).contains("50000 / 200000 (25%)"),
            "占用率应来自 context_percent: {}",
            system_text(&app)
        );
    }

    /// /status 的自检段：主视图列主 agent 的发现（档位词 + 原因），观察子 agent
    /// 时列它自己的；没有发现写「自检通过」
    #[tokio::test]
    async fn status_lists_the_readiness_findings_of_the_observed_agent() {
        use crate::app::ObserveTarget;
        use crate::tests::{readiness_finding, roster_entry};
        use wem_protocol::wire::agent::session::{
            ReadinessLevelView, RosterStatus, SessionRosterView,
        };

        let mut app = crate::tests::test_app().await;
        app.handle_slash_command("/status");
        assert!(
            system_text(&app).contains("自检通过"),
            "没有发现就说通过: {}",
            system_text(&app)
        );

        let mut main = roster_entry("main", RosterStatus::Idle);
        main.readiness = vec![
            readiness_finding(ReadinessLevelView::Error, "模型 'm' 未注册"),
            readiness_finding(ReadinessLevelView::Warning, "工作目录不存在：/w"),
        ];
        let mut sub = roster_entry("sub-1", RosterStatus::Running);
        sub.readiness = vec![readiness_finding(
            ReadinessLevelView::Warning,
            "端点 official 缺少 api_key",
        )];
        app.units.apply_roster(SessionRosterView {
            main_agent: main,
            sub_agents: vec![sub],
            tasks: Vec::new(),
        });

        app.handle_slash_command("/status");
        let text = system_text(&app);
        assert!(text.contains("[错误] 模型 'm' 未注册"), "{text}");
        assert!(text.contains("[警告] 工作目录不存在：/w"), "{text}");

        app.units.set_observe(ObserveTarget::Sub("sub-1".into()));
        app.handle_slash_command("/status");
        let text = system_text(&app);
        assert!(text.contains("[警告] 端点 official 缺少 api_key"), "{text}");
        assert!(
            !text.contains("模型 'm' 未注册"),
            "观察子 agent 时列的是它自己的发现: {text}"
        );
    }

    /// /tasks：底部条只留在跑的任务，终态从这里查——命令、状态词、退出码一个不少
    #[tokio::test]
    async fn tasks_command_lists_finished_tasks_with_exit_code() {
        use wem_protocol::wire::agent::session::{RosterStatus, SessionRosterView};

        let mut app = crate::tests::test_app().await;
        let mut done = crate::tests::roster_entry("t-done", RosterStatus::Done);
        done.agent_id = Some("main".into());
        done.summary = "cargo build --release".into();
        done.exit_code = Some(0);
        done.started_at = Some("2026-12-15T15:00:00Z".into());
        done.finished_at = Some("2026-12-15T15:00:12Z".into());
        let mut failed = crate::tests::roster_entry("t-fail", RosterStatus::Failed);
        failed.agent_id = Some("main".into());
        failed.summary = "cargo test".into();
        failed.exit_code = Some(3);
        app.units.apply_roster(SessionRosterView {
            main_agent: crate::tests::roster_entry("main", RosterStatus::Idle),
            sub_agents: Vec::new(),
            tasks: vec![done, failed],
        });
        app.handle_slash_command("/tasks");
        let text = system_text(&app);
        assert!(text.contains("任务 2 条"), "{text}");
        assert!(
            text.contains("已完成 (exit 0) · 12s · cargo build --release"),
            "{text}"
        );
        assert!(text.contains("失败 (exit 3) · cargo test"), "{text}");
    }

    /// /status 的思考档位行：生效档与来源来自当前视角的名册行（主视图主 agent、
    /// 观察子 agent 时它自己的）；被夹取时点明模型只支持哪些档、按哪一档生效
    #[tokio::test]
    async fn status_shows_the_effective_thinking_level_and_its_source() {
        use crate::app::ObserveTarget;

        let mut app = crate::tests::test_app().await;
        // 名册还没到：没有档位事实，显示占位符而不是编一个 off
        app.handle_slash_command("/status");
        assert!(
            system_text(&app).contains("thinking -"),
            "{}",
            system_text(&app)
        );

        app.units.apply_roster(roster_with_thinking(
            ThinkingLevelView::Medium,
            ThinkingSourceView::Model,
            vec![
                ThinkingLevelView::Off,
                ThinkingLevelView::Medium,
                ThinkingLevelView::High,
            ],
        ));
        app.handle_slash_command("/status");
        assert!(
            system_text(&app).contains("thinking medium（模型默认）"),
            "{}",
            system_text(&app)
        );

        // 观察子 agent：显示它自己的那一行，主 agent 的不顶替
        let mut sub = crate::tests::roster_entry("sub-1", RosterStatus::Running);
        sub.thinking = ThinkingLevelView::Low;
        sub.thinking_source = ThinkingSourceView::Endpoint;
        sub.thinking_levels = vec![ThinkingLevelView::Off, ThinkingLevelView::Low];
        app.units.apply_roster(SessionRosterView {
            main_agent: roster_with_thinking(
                ThinkingLevelView::Medium,
                ThinkingSourceView::Model,
                vec![ThinkingLevelView::Off, ThinkingLevelView::Medium],
            )
            .main_agent,
            sub_agents: vec![sub],
            tasks: Vec::new(),
        });
        app.units.set_observe(ObserveTarget::Sub("sub-1".into()));
        app.handle_slash_command("/status");
        assert!(
            system_text(&app).contains("thinking low（端点默认）"),
            "{}",
            system_text(&app)
        );

        // 被夹取：点明模型只支持哪几档、按哪一档生效
        app.units.apply_roster(roster_with_thinking(
            ThinkingLevelView::Medium,
            ThinkingSourceView::Clamped,
            vec![ThinkingLevelView::Off, ThinkingLevelView::Medium],
        ));
        app.units.set_observe(ObserveTarget::Main);
        app.handle_slash_command("/status");
        assert!(
            system_text(&app)
                .contains("thinking medium（夹取：模型只支持 [off, medium]，按 medium 生效）"),
            "{}",
            system_text(&app)
        );
    }

    /// 切模型回执：同一次请求带了思考档位就补一句「思考档位：档（会话）」；
    /// 没动过档位（thinking 缺席）不提档位
    #[tokio::test]
    async fn the_model_switch_receipt_mentions_a_thinking_level_only_when_it_was_set() {
        use crate::app::async_ops::CommandBus;
        use crossterm::event::KeyCode;

        let (mut app, _daemon) = crate::tests::test_app_with_daemon().await;
        app.drain_backend_commands();
        app.agent.models = vec![crate::tests::model_entry(
            "test/test",
            ThinkingLevelView::Medium,
            &[
                ThinkingLevelView::Off,
                ThinkingLevelView::Medium,
                ThinkingLevelView::High,
            ],
        )];

        // 没动过档位：Enter 只交模型，回执只有模型那一句
        app.open_model_picker();
        app.drain_backend_commands();
        app.handle_key(crate::tests::key(KeyCode::Enter));
        let mut bus = CommandBus::spawn(app.agent.client.clone());
        for envelope in app.drain_backend_commands() {
            bus.send(envelope).expect("总线刚起跑，send 不会失败");
        }
        let result = bus.test_result().await.expect("后台结果");
        app.apply_backend_result(result);
        assert_eq!(system_text(&app), "✓ 模型已切为 test/test");

        // → 一次再 Enter：模型与档位同一条命令交出去，回执补一句档位
        app.open_model_picker();
        app.drain_backend_commands();
        app.handle_key(crate::tests::key(KeyCode::Right));
        app.handle_key(crate::tests::key(KeyCode::Enter));
        let mut bus = CommandBus::spawn(app.agent.client.clone());
        for envelope in app.drain_backend_commands() {
            bus.send(envelope).expect("总线刚起跑，send 不会失败");
        }
        let result = bus.test_result().await.expect("后台结果");
        app.apply_backend_result(result);
        assert_eq!(
            system_text(&app),
            "✓ 模型已切为 test/test，思考档位：high（会话）"
        );
    }
}
