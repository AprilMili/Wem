//! 会话对外视图：内核读模型（成员快照、会话全景、名册、元数据）+ 成员表查询与寻址
//!
//! 变化的理由：界面与 RPC 想看会话里有什么（成员、任务、上下文、审批挂起项）
//! 时，读模型的形状会变——成员表本身不会。成员行的改写不变量在 state，这里
//! 只有读侧：快照、寻址、标签、状态归并、元数据信号。出线的那份由 daemon
//! 投影（wem-daemon 的 api/wire/projection.rs）。

use std::sync::Arc;

use tokio::sync::{Mutex, broadcast};

use crate::agent::AgentKind;
use crate::agent::assembly::Finding;
use crate::agent::config::{EffectiveThinking, SessionAgentSettings, ThinkingLayer};
use crate::agent::runtime::AgentRunState;
use crate::agent::runtime::RunEnded;
use crate::agent::sessions::MAIN_AGENT_ID;
use crate::repo::agent_repo::main_agent_key;
use wem_agent_core::model::ThinkingLevel;

use crate::agent::context::{ContextStats, ContextView};
use crate::agent::runtime::{
    AgentRuntime, ApprovalRequest, AssembleRequest, AssemblyMode, CompactStatus, CompactionHistory,
    ContextReport, PendingInteraction, QuestionRequest, effective_context_budget_tokens,
};
use crate::agent::sessions::types::SnapshotError;
use crate::repo::session_repo::{HistoryEntry, HistoryPage};

use crate::agent::tools::AgentToolSet;

use super::state::{AgentEntry, AgentTransition, Session};

// ─── 内核侧读模型 ───────────────────────────────────────────
//
// 出线用的 AgentSnapshot / SessionSnapshot 住在 wem-protocol，由 daemon 从这里
// 投影过去：形状一致是刻意的（界面看到的样子不因内核怎么存而变），差别只有
// 消息与种类——这里带的是消息记录与内核枚举。resumed_from 不在这里：那是订阅
// 续传的事，属于出线那一刻才知道的事实，由 daemon 填。

/// 一个成员的完整可恢复状态（内核形状）。
pub struct AgentView {
    pub session_id: String,
    pub agent_id: String,
    pub kind: AgentKind,
    pub parent: Option<String>,
    pub name: String,
    pub summary: String,
    /// 运行状态；None = 休眠（运行时已释放，无状态可读）
    pub run_state: Option<AgentRunState>,
    /// 会话级设置（模型、思考档、来源开关）；出生事实不在这里，在运行时与登记行
    pub settings: SessionAgentSettings,
    /// 生效的思考档（与取接口那一轮同一个合流）与当前模型能选的档
    pub thinking: EffectiveThinking,
    pub thinking_levels: Vec<ThinkingLevel>,
    pub history: HistoryPage,
    pub stream_epoch: String,
    pub last_seq: u64,
    /// 挂起审批的事实（回执通道不在快照里）
    pub pending_approval: Option<ApprovalRequest>,
    pub pending_question: Option<QuestionRequest>,
    /// 此刻的上下文报告（账对外的唯一出口）。出线那份只取最近一次上报与占用、预算
    pub context_report: ContextReport,
    pub last_run: Option<RunEnded>,
}

/// 休眠成员没有运行时，也就没有账：一份空报告（额度未知为 0、没有采样）
fn dormant_report() -> ContextReport {
    ContextReport {
        step: None,
        budget_tokens: 0,
        used: Default::default(),
        compact: CompactStatus::Idle,
        recent_usage: Vec::new(),
        segments: Vec::new(),
        history: CompactionHistory::default(),
        warnings: Vec::new(),
        facts: Vec::new(),
    }
}

/// 会话的完整读模型（内核形状）：主 agent 的快照里历史带着消息记录。
pub struct SessionView {
    pub session_id: String,
    pub folder: Option<String>,
    pub roster: SessionRoster,
    /// 排队区的条目原样出读模型：id 与内容 / 档位一起给，daemon 投影出线
    pub queued_inputs: Vec<crate::agent::inbox::PendingMessage>,
    pub main_agent: AgentView,
}

/// 会话元数据（订阅推送的全部内容）：名册与排队输入。
/// 不含主 agent 的快照——推送是高频的，快照要读历史与用量。
pub struct SessionMetadata {
    pub session_id: String,
    pub roster: SessionRoster,
    pub queued_inputs: Vec<crate::agent::inbox::PendingMessage>,
}

/// 一条执行单元此刻的状态（内核自己这一份；线上那份在 wem-protocol，由 daemon 投影）。
/// 两套来源并成一档词汇：agent 的 settled 与任务的 done、error 与 failed、
/// cancelling 与 releasing 在界面本来就画同一个字。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RosterStatus {
    Idle,
    Running,
    WaitingForUser,
    /// 在途的取消或释放：一轮正要结束
    Cancelling,
    /// 运行时已释放，这一行还在（界面不展示）
    Hibernated,
    /// 结束了：agent 的一轮落定，或任务正常跑完
    Done,
    /// 失败了：agent 报错，或任务非正常退出
    Failed,
    Cancelled,
    TimedOut,
}

impl RosterStatus {
    /// 给模型看那一行（agent 池清单）用的状态词。线上名字走 serde，不在这里
    pub fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Running => "running",
            Self::WaitingForUser => "waiting for user",
            Self::Cancelling => "cancelling",
            Self::Hibernated => "hibernated",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::TimedOut => "timed out",
        }
    }
}

/// agent 运行时的状态 → 名册那一栏。settled 与任务的 done 同为「结束了」，
/// error 与 failed 同为「失败了」：两套来源在线上只有一份词汇
fn roster_status_of(state: crate::agent::runtime::AgentRunState) -> RosterStatus {
    use crate::agent::runtime::AgentRunState;
    match state {
        AgentRunState::Idle => RosterStatus::Idle,
        AgentRunState::Running => RosterStatus::Running,
        AgentRunState::WaitingForUser => RosterStatus::WaitingForUser,
        AgentRunState::Settled => RosterStatus::Done,
        AgentRunState::Error => RosterStatus::Failed,
    }
}

/// `BackgroundStatus` → 名册那一栏：整个仓库只有这一份 match
fn task_status(status: &wem_agent_core::agent::background::BackgroundStatus) -> RosterStatus {
    use wem_agent_core::agent::background::BackgroundStatus;
    match status {
        BackgroundStatus::Running => RosterStatus::Running,
        BackgroundStatus::Done { .. } => RosterStatus::Done,
        BackgroundStatus::Failed(_) => RosterStatus::Failed,
        BackgroundStatus::Cancelled => RosterStatus::Cancelled,
        BackgroundStatus::TimedOut => RosterStatus::TimedOut,
    }
}

/// 单个执行单元的登记条目（主 agent / Sub agent / 后台任务通用）。
pub struct RosterEntry {
    pub id: String,
    /// 拥有这条记录的 agent；主/子 agent 行是自身，任务行是发起者
    pub agent_id: Option<String>,
    /// 用户可见的名字（子 agent 由主 agent 派发时命名；主 agent / 后台任务为空）
    pub name: String,
    /// 用户可见摘要（Sub = 最近任务或最近一轮结果；bash = 命令串）。主 agent 留空——它的状态在
    /// `status` 里，不再把同一件事写成一段文字
    pub summary: String,
    /// 这一行此刻的状态
    pub status: RosterStatus,
    /// agent 行实际生效的模型名；任务行留空——后台命令不跑模型
    pub model: String,
    /// agent 行实际生效的思考档（要的档、来源层、夹没夹过）与当前模型能选的档。
    /// 任务行不跑模型：记 off（全局、未夹），能选的只有 off
    pub thinking: EffectiveThinking,
    pub thinking_levels: Vec<ThinkingLevel>,
    /// 该 agent 名下仍在跑的后台任务数。「空闲」与「空闲但还在等后台任务」
    /// 是两种状态：后者不该被休眠掉
    pub running_tasks: u32,
    /// 任务起跑时间（RFC3339）。主/子 agent 行没有
    pub started_at: Option<String>,
    /// 终态时间。只有任务行进了终态才有
    pub finished_at: Option<String>,
    /// 命令任务的退出码。终态且取得到才有
    pub exit_code: Option<i32>,
    /// 装配自检的发现（空 = 都过了）。任务行恒空——后台命令不装 agent
    pub readiness: Vec<Finding>,
}

/// 会话名下执行单元的一览（进程表视图）。主 agent 与 Sub 由内核内存侧产出，
/// 后台任务由登记表补齐。
pub struct SessionRoster {
    pub main_agent: RosterEntry,
    /// fork 出生 / 派发出生的 Sub agent
    pub sub_agents: Vec<RosterEntry>,
    /// 会话的长任务（后台命令；子 agent 在 sub_agents）
    pub tasks: Vec<RosterEntry>,
}

/// 成员快照行：从成员表 clone 出来（id / 摘要 / runtime 句柄），
/// 读锁随收集结束释放——后续 await 不再占成员表的锁
struct MemberSnapshot {
    id: String,
    name: String,
    summary: String,
    runtime: Option<Arc<Mutex<AgentRuntime>>>,
    transition: Option<AgentTransition>,
}

impl Session {
    /// 子 agent 数量（池上限判断用）。表里除主 agent 外全是子 agent
    pub(crate) fn sub_count(&self) -> usize {
        self.sub_agents.len()
    }

    /// 全部成员的 id（主 agent 在前）。销毁时按这些键删各自的对话记录——
    /// 成员表是它们的唯一引用者
    pub(crate) fn member_ids(&self) -> Vec<String> {
        let mut ids = vec![main_agent_key(&self.id)];
        ids.extend(self.sub_agents.iter().map(|entry| entry.key().clone()));
        ids
    }

    /// 子成员快照（锁外读取的第一步）：主 agent 之外全部成员的
    /// id / 摘要 / runtime 句柄——收集完读锁即释放
    async fn sub_snapshots(&self) -> Vec<MemberSnapshot> {
        let entries: Vec<(String, Arc<Mutex<AgentEntry>>)> = self
            .sub_agents
            .iter()
            .map(|entry| (entry.key().clone(), entry.value().clone()))
            .collect();
        let mut snapshots = Vec::with_capacity(entries.len());
        for (id, entry) in entries {
            let entry = entry.lock().await;
            snapshots.push(MemberSnapshot {
                id,
                name: entry.name.clone(),
                summary: entry.summary.clone(),
                runtime: entry.runtime.clone(),
                transition: entry.transition,
            });
        }
        snapshots
    }

    /// 把「id 或名字」解析成成员表里的规范 id（寻址点统一入口：
    /// send_to_sub_agent 主→子、release_agent、task_terminate）。id 命中优先；
    /// 否则按名字唯一匹配；都没有返回 None。主 agent 无名，只能按 "main" 命中
    pub(super) async fn resolve_agent(&self, needle: &str) -> Option<String> {
        if needle == MAIN_AGENT_ID {
            return Some(MAIN_AGENT_ID.to_string());
        }
        if self.sub_agents.contains_key(needle) {
            return Some(needle.to_string());
        }
        if needle.is_empty() {
            return None;
        }
        let entries: Vec<(String, Arc<Mutex<AgentEntry>>)> = self
            .sub_agents
            .iter()
            .map(|entry| (entry.key().clone(), entry.value().clone()))
            .collect();
        for (id, entry) in entries {
            let entry = entry.lock().await;
            if !entry.name.is_empty() && entry.name == needle {
                return Some(id);
            }
        }
        None
    }

    /// 子 Agent 展示名在会话内是否已被占用。空名字表示无名，不参与冲突。
    pub(crate) async fn sub_agent_name_taken(&self, name: &str) -> bool {
        if name.is_empty() {
            return false;
        }
        let entries: Vec<Arc<Mutex<AgentEntry>>> = self
            .sub_agents
            .iter()
            .map(|entry| entry.value().clone())
            .collect();
        for entry in entries {
            if entry.lock().await.name == name {
                return true;
            }
        }
        false
    }

    /// 成员的展示标签：有名用「名字」，无名回退 id。通知文案用
    pub(super) async fn agent_label(&self, agent_id: &str) -> String {
        if agent_id == MAIN_AGENT_ID {
            return MAIN_AGENT_ID.to_string();
        }
        let Some(entry) = self.sub_agents.get(agent_id).map(|e| e.value().clone()) else {
            return agent_id.to_string();
        };
        let name = entry.lock().await.name.clone();
        if name.is_empty() {
            agent_id.to_string()
        } else {
            format!("「{name}」")
        }
    }

    pub(super) async fn sub_runtimes(&self) -> Vec<Arc<Mutex<AgentRuntime>>> {
        let entries: Vec<Arc<Mutex<AgentEntry>>> = self
            .sub_agents
            .iter()
            .map(|entry| entry.value().clone())
            .collect();
        let mut runtimes = Vec::with_capacity(entries.len());
        for entry in entries {
            if let Some(runtime) = entry.lock().await.runtime.clone() {
                runtimes.push(runtime);
            }
        }
        runtimes
    }

    // ─── 元数据信号与工具集变化 ───────────────────

    pub fn subscribe_metadata(&self) -> broadcast::Receiver<String> {
        self.metadata_tx.subscribe()
    }

    pub(crate) fn signal_metadata(&self) {
        let _ = self.metadata_tx.send(self.id.clone());
    }

    /// 工具目录变化进入本 Session 的元数据通道；Session 移出内存后任务退出。
    pub(crate) fn watch_tool_changes(self: &Arc<Self>) {
        let mut changes = self.deps.tools.subscribe_changes();
        let session = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                match changes.recv().await {
                    Ok(_) => {
                        let Some(session) = session.upgrade() else {
                            break;
                        };
                        session.signal_metadata();
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
    }

    // ─── 全景与快照投影 ─────────────────────────

    pub async fn agent_history(
        &self,
        agent_id: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<HistoryPage, SnapshotError> {
        let log = if agent_id == MAIN_AGENT_ID {
            self.agent_message_log()
        } else {
            self.deps.agent_message_log(agent_id)
        };
        log.history_page(cursor, limit)
            .map_err(SnapshotError::Storage)
    }

    /// 某个成员的运行时与角色：主 agent 直接取，子 agent 查登记表（休眠的没有运行时）
    async fn member_runtime(
        &self,
        agent_id: &str,
    ) -> Result<(Arc<tokio::sync::Mutex<AgentRuntime>>, AgentKind), String> {
        if agent_id == MAIN_AGENT_ID {
            return Ok((self.runtime(), AgentKind::Main));
        }
        let entry = self
            .sub_agents
            .get(agent_id)
            .map(|entry| entry.value().clone())
            .ok_or_else(|| format!("agent {agent_id} 不存在"))?;
        let runtime = entry
            .lock()
            .await
            .runtime
            .clone()
            .ok_or_else(|| format!("agent {agent_id} 当前没有运行时"))?;
        Ok((runtime, AgentKind::Sub))
    }

    /// 某个成员此刻的上下文报告：daemon 收到 ContextChanged 信号后查小数字走这里，
    /// 不经预览——组装之后状态没变就是那一步的报告，变了自己现算
    pub async fn context_report(&self, agent_id: &str) -> Result<ContextReport, String> {
        let (runtime, _) = self.member_runtime(agent_id).await?;
        // 先取管理器的句柄、放下运行时锁再问：管理器的锁可能被组装长时间持有
        let context = runtime.lock().await.context_handle();
        Ok(context.report().await)
    }

    /// 组装下一次 Step 的只读上下文预览：报告（账对外的唯一读模型）加组合产物
    /// （线上条目正文的来源）。预览不压缩、不动环境基线、不调模型
    pub async fn context_view(&self, agent_id: &str) -> Result<ContextView, String> {
        let (runtime, kind) = self.member_runtime(agent_id).await?;
        let (
            settings,
            context_manager,
            context_generation,
            working_dir,
            system_prompt_override,
            tool_schema_budget_tokens,
            user_context,
            roster_summary,
            permission,
            allowed_tools,
            denied_tools,
            agent_key,
        ) = {
            let runtime = runtime.lock().await;
            (
                self.settings_of(agent_id).unwrap_or_default(),
                runtime.context_manager.clone(),
                runtime.context_generation,
                runtime.working_dir.clone(),
                runtime.system_prompt_override.clone(),
                runtime.tool_schema_budget_tokens,
                runtime.user_context.clone(),
                runtime.roster_summary.clone(),
                runtime.permission(),
                runtime.allowed_tools.clone(),
                runtime.denied_tools.clone(),
                // 主 agent 的关联键是空串：组装请求按它认主
                runtime.agent_id.clone().unwrap_or_default(),
            )
        };
        // 免打扰开关的事实取权限引擎的快照；引擎锁在运行时锁之外再拿——
        // 引擎改规则时会与审批写同一条账，嵌着锁等它会让运行时上的投递一起卡住
        let permission_bypass = permission.lock().await.snapshot().bypass;
        let current = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        let shown = current.catalog.resolve_window(&settings);
        let limits = crate::agent::sessions::settings::load(&self.deps.settings).context_limits;
        let context_budget_tokens =
            effective_context_budget_tokens(shown.context_window, limits.max_tokens_for(kind));
        // 与循环同一条解析：出生名单 × 注册表此刻的状态，预算取出生档案里的那一个数。
        // 预览在循环外造请求，这一次解析是必要的；算好的表整个交给管理器
        let tool_set = Arc::new(AgentToolSet::resolve(
            &self.deps.tools,
            allowed_tools.as_deref(),
            &denied_tools,
            &self.id,
            &agent_key,
            tool_schema_budget_tokens,
        ));
        let assembled = context_manager
            .assemble(
                AssembleRequest {
                    working_dir,
                    step: 0,
                    model: shown.model.to_string(),
                    system_prompt_override,
                    tools: tool_set,
                    context_budget_tokens,
                    user_context,
                    roster_summary,
                    permission_bypass,
                },
                AssemblyMode::Preview,
            )
            .await?;
        let report = assembled.report;
        let context = assembled.context.ok_or_else(|| {
            "上下文管理器在预览模式下没有交回组合产物：线上的条目正文从它来".to_string()
        })?;
        // 统计口径与条目同源：环境项按条目分类数，消息按索引数（按类别一轴）
        let mut messages = Vec::new();
        for entry in &context.entries {
            if let wem_agent_core::agent::runtime::ContextEntry::Message(message) = entry {
                messages.push(message.clone());
            }
        }
        let environment_count = context
            .entries
            .iter()
            .filter(|entry| {
                entry.context_type() == wem_agent_core::agent::runtime::ContextType::Environment
            })
            .count()
            // system 与工具声明是字段（恒在），仍是环境项的两个
            + 2;
        let index = crate::agent::message_index::MessageIndex::from_messages(&messages);
        Ok(ContextView {
            model: shown.model.to_string(),
            generation: context_generation,
            context,
            stats: ContextStats {
                environment_count,
                message_count: index.message_count,
                by_kind: index.by_kind.into_iter().collect(),
            },
            report,
        })
    }

    /// 构造可订阅的 Agent 快照。历史来自 AgentMessageLog，而不是模型上下文窗口。
    pub async fn agent_snapshot(
        &self,
        agent_id: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<AgentView, SnapshotError> {
        let history = self.agent_history(agent_id, cursor, limit).await?;
        let (kind, parent, name, summary, runtime) = if agent_id == MAIN_AGENT_ID {
            (
                AgentKind::Main,
                None,
                self.main_agent.name.clone(),
                self.main_agent.summary.clone(),
                Some(self.runtime()),
            )
        } else {
            let entry = self
                .sub_agents
                .get(agent_id)
                .map(|entry| entry.value().clone())
                .ok_or_else(|| SnapshotError::NotFound(format!("agent {agent_id}")))?;
            let entry = entry.lock().await;
            (
                AgentKind::Sub,
                Some(MAIN_AGENT_ID.to_string()),
                entry.name.clone(),
                entry.summary.clone(),
                entry.runtime.clone(),
            )
        };

        let stream = self
            .agent_stream(agent_id)
            .await
            .ok_or_else(|| SnapshotError::NotFound(format!("agent {agent_id} 的事件流")))?;
        let (settings, run_state, context_report, pending_approval, pending_question) =
            if let Some(runtime) = runtime.as_ref() {
                // 先读运行时、放锁，再单独锁上下文管理器：压缩会在 cm 锁内跨网络
                // await（最长 120s），若这里持着 runtime 锁等 cm，start_chat /
                // abort / 通知注入会一起卡住
                let (settings, run_state, cm, pending_approval, pending_question) = {
                    let rt = runtime.lock().await;
                    let (pending_approval, pending_question) = match rt.pending_interaction.view() {
                        Some(PendingInteraction::Approval { request, .. }) => {
                            (Some(request.clone()), None)
                        }
                        Some(PendingInteraction::Question { request, .. }) => {
                            (None, Some(request.clone()))
                        }
                        None => (None, None),
                    };
                    (
                        self.settings_of(agent_id).unwrap_or_default(),
                        rt.state(),
                        rt.context_manager.clone(),
                        pending_approval,
                        pending_question,
                    )
                };
                let report = cm.report().await;
                (
                    settings,
                    run_state,
                    report,
                    pending_approval,
                    pending_question,
                )
            } else {
                // 休眠成员：登记行里的设置就是它的全部（唤醒时读的也是这一份）
                let settings = self
                    .deps
                    .db
                    .as_ref()
                    .and_then(|db| crate::repo::agent_repo::get_record(db, agent_id))
                    .map(|record| record.settings)
                    .unwrap_or_default();
                (settings, AgentRunState::Idle, dormant_report(), None, None)
            };
        let last_run = history.entries.iter().rev().find_map(|entry| match entry {
            HistoryEntry::RunEnded { run, .. } => Some(run.clone()),
            _ => None,
        });
        let current = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        let shown = current.catalog.resolve_window(&settings);
        let (thinking, thinking_levels) = (shown.thinking, shown.thinking_levels);
        Ok(AgentView {
            session_id: self.id.clone(),
            agent_id: agent_id.to_string(),
            kind,
            parent,
            name,
            summary,
            // 休眠就是这个字段为 None：运行时一释放，就没有状态可读
            run_state: runtime.is_some().then_some(run_state),
            settings,
            thinking,
            thinking_levels,
            history,
            stream_epoch: stream.epoch().to_string(),
            last_seq: stream.last_seq(),
            pending_approval,
            pending_question,
            context_report,
            last_run,
        })
    }

    /// 会话全景：成员表（子 agent）+ 统一任务表（后台命令）
    pub async fn roster(&self) -> SessionRoster {
        // 快照后锁外读状态：成员表的读锁不跨 await（跨了会堵住同分片的
        // 写操作——spawn / complete / cancel 全排队）
        let main_runtime = self.runtime();
        let snapshot = self.sub_snapshots().await;
        // 每个 agent 名下仍在跑的后台任务数：runtime 状态为 Idle 但还有任务在跑，
        // 与真正空闲是两回事——休眠判定与界面展示都靠它区分
        let mut running_tasks: std::collections::HashMap<String, u32> =
            std::collections::HashMap::new();
        for task in self.tasks.list() {
            if !task.status.is_terminal() {
                *running_tasks.entry(task.agent_id.clone()).or_default() += 1;
            }
        }
        // 模型、窗口与思考档按同一个合流算（空串落默认的判据只在 catalog 的
        // resolve_window 一处）：名册显示的就是本轮真正用的，不是可能为空的原始设置值
        let catalog = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        let shown_of = |agent_id: &str| {
            let settings = self.member_settings(agent_id).unwrap_or_default();
            let shown = catalog.catalog.resolve_window(&settings);
            (
                shown.model.to_string(),
                shown.thinking,
                shown.thinking_levels,
            )
        };
        let main_status = roster_status_of(main_runtime.lock().await.state());
        let (main_model, main_thinking, main_thinking_levels) = shown_of(MAIN_AGENT_ID);
        let main_readiness = self.readiness_of(MAIN_AGENT_ID).await;
        let mut sub_agents = Vec::new();
        for m in snapshot {
            // 有运行时的在 rt 锁内读状态；休眠成员（runtime 已销毁）状态由 None
            // 直接表达，设置从登记行读——唤醒路径读的也是这份设置
            let runtime_status = match &m.runtime {
                Some(rt) => roster_status_of(rt.lock().await.state()),
                None => RosterStatus::Hibernated,
            };
            let shown = shown_of(&m.id);
            let (model, thinking, thinking_levels) = shown;
            // 在途的取消/释放压过运行时状态：它描述的正是「即将结束」
            let status = match m.transition {
                Some(AgentTransition::Cancel) | Some(AgentTransition::Release) => {
                    RosterStatus::Cancelling
                }
                None => runtime_status,
            };
            let owned = running_tasks.get(&m.id).copied().unwrap_or(0);
            let readiness = self.readiness_of(&m.id).await;
            sub_agents.push(RosterEntry {
                id: m.id.clone(),
                agent_id: Some(m.id),
                name: m.name,
                summary: m.summary,
                status,
                model,
                thinking,
                thinking_levels,
                running_tasks: owned,
                started_at: None,
                finished_at: None,
                exit_code: None,
                readiness,
            });
        }
        let roster = SessionRoster {
            main_agent: RosterEntry {
                id: MAIN_AGENT_ID.to_string(),
                agent_id: Some(MAIN_AGENT_ID.to_string()),
                name: String::new(),
                summary: String::new(),
                status: main_status,
                model: main_model,
                thinking: main_thinking,
                thinking_levels: main_thinking_levels,
                running_tasks: running_tasks.get(MAIN_AGENT_ID).copied().unwrap_or(0),
                started_at: None,
                finished_at: None,
                exit_code: None,
                readiness: main_readiness,
            },
            sub_agents,
            // 活跃 + 最近终态（终态行的条数上限就是登记表自己的那个：
            // settle::MAX_TERMINAL_TASKS，prune 时早把更旧的淘汰了，这里不另造 N）
            tasks: order_task_rows(self.tasks.list())
                .iter()
                .map(|r| task_row(r))
                .collect(),
        };
        // 占用摘要写回上下文管理器：环境采集在组装链路里看不到会话成员，
        // 这份摘要由它带进环境层（一变就走尾部增量，不打断对话）
        let (used, max) = self.sub_pool_usage();
        let summary = if used == 0 {
            String::new()
        } else {
            let hibernated = self
                .sub_agents
                .iter()
                .filter(|e| {
                    e.value()
                        .try_lock()
                        .map(|entry| entry.runtime.is_none())
                        .unwrap_or(false)
                })
                .count();
            let mut text = format!("{used}/{max}");
            if hibernated > 0 {
                text.push_str(&format!("（{hibernated} hibernated）"));
            }
            text
        };
        // 只在拿得到锁时写：roster 是高频调用（每次元数据推送都会走），
        // 为了一行环境摘要去排运行时的锁不值得——错过这轮，下一轮补上
        //（写法走 try_lock：实现内部的锁拿不到就跳过，语义不变）
        if let Ok(mut runtime) = self.runtime().try_lock() {
            runtime.roster_summary = summary;
        }
        roster
    }

    /// 某个成员的装配自检（roster 行与装配点共用同一份判据）。休眠成员也照算：
    /// 五项检查只读设置、工作目录、目录快照与会话级工具箱，没有运行时也算得出来
    pub async fn readiness_of(&self, agent_id: &str) -> Vec<Finding> {
        let Some(settings) = self.member_settings(agent_id) else {
            return Vec::new();
        };
        let Some(working_dir) = self.working_dir_of(agent_id).await else {
            return Vec::new();
        };
        let catalog = crate::agent::catalog::snapshot::load(&self.deps.catalog);
        crate::agent::assembly::readiness(&settings, &working_dir, &self.deps.tools, &catalog)
    }

    /// 成员此刻的会话级设置：活设置表优先，休眠成员从登记行读（唤醒时读的也是这一份）
    fn member_settings(&self, agent_id: &str) -> Option<SessionAgentSettings> {
        if let Some(settings) = self.settings_of(agent_id) {
            return Some(settings);
        }
        let key = if agent_id == MAIN_AGENT_ID {
            crate::repo::agent_repo::main_agent_key(&self.id)
        } else {
            agent_id.to_string()
        };
        self.deps
            .db
            .as_ref()
            .and_then(|db| crate::repo::agent_repo::get_record(db, &key))
            .map(|record| record.settings)
    }

    /// 完整会话快照：Session 元数据 + 主 Agent 的原子快照。
    pub async fn snapshot(&self) -> Result<SessionView, SnapshotError> {
        let main_agent = self.agent_snapshot(MAIN_AGENT_ID, None, 100).await?;
        Ok(SessionView {
            session_id: self.id.clone(),
            folder: self.folder.clone(),
            roster: self.roster().await,
            queued_inputs: self.queued_inputs().await,
            main_agent,
        })
    }

    /// Session 元数据订阅的当前投影。
    pub async fn metadata(&self) -> SessionMetadata {
        SessionMetadata {
            session_id: self.id.clone(),
            roster: self.roster().await,
            queued_inputs: self.queued_inputs().await,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::agent::config::{
        AgentRecord, BirthRecord, EffectiveThinking, SessionAgentSettings, ThinkingLayer,
    };

    use crate::agent::sessions::settings::SessionSettings;
    use wem_agent_core::model::ThinkingLevel::{High, Low, Medium, Off};

    /// 会话快照带运行时设置：快照读的是「会话当前在用的模型」（set_model 改的
    /// 就是这个字段），客户端据此恢复——而不必依赖全局默认
    #[tokio::test]
    async fn session_snapshot_carries_current_model() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let id = mgr
            .create_session(AgentRecord {
                settings: SessionAgentSettings {
                    model: "m-a".into(),
                    ..Default::default()
                },
                ..Default::default()
            })
            .expect("create session");
        let snap = mgr.session_snapshot(&id).await.expect("会话应可快照");
        assert_eq!(snap.main_agent.settings.model, "m-a");
        // 运行期改设置（等价 set_model 的效果）→ 快照跟着变
        {
            let session = mgr.get_session(&id).unwrap();
            let key = crate::repo::agent_repo::main_agent_key(&id);
            let mut settings = session.settings_of(&key).expect("主 agent 设置在表里");
            settings.model = "m-b".into();
            session
                .agent_settings
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(key, settings);
        }
        let snap = mgr.session_snapshot(&id).await.unwrap();
        assert_eq!(snap.main_agent.settings.model, "m-b");
    }

    #[tokio::test]
    async fn agent_snapshot_lifecycle_is_derived_from_runtime() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        mgr.get_session(&id)
            .unwrap()
            .runtime()
            .lock()
            .await
            .set_state(crate::agent::runtime::AgentRunState::Running);

        let snapshot = mgr
            .agent_snapshot(&id, "main", None, 10)
            .await
            .expect("main snapshot");
        assert_eq!(
            snapshot.run_state,
            Some(crate::agent::runtime::AgentRunState::Running)
        );
    }

    #[tokio::test]
    async fn session_snapshot_carries_roster_and_queue() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        let runtime = mgr.get_session(&id).unwrap().runtime();
        runtime
            .lock()
            .await
            .inbox
            .enqueue(crate::agent::inbox::PendingMessage {
                id: "q1".into(),
                input: crate::agent::inbox::QueuedInput {
                    message: crate::agent::message::AgentMessage::user("queued"),
                    priority: 1,
                    timing: crate::agent::inbox::DeliveryTiming::NextTurn,
                    origin: crate::agent::inbox::InputOrigin {
                        kind: "user".into(),
                        id: None,
                        display_name: None,
                    },
                },
            });

        let view = mgr.session_snapshot(&id).await.expect("会话应有读模型");
        assert_eq!(view.session_id, id);
        assert_eq!(view.roster.main_agent.id, "main");
        assert_eq!(view.queued_inputs.len(), 1);
        assert_eq!(
            view.queued_inputs[0]
                .input
                .message
                .text_content()
                .unwrap_or_default()
                .to_string(),
            "queued"
        );
    }

    #[tokio::test]
    async fn agent_snapshot_recovers_history_and_terminal_fact() {
        let (mgr, _data_root) = crate::tests::registry_with_db(SessionSettings::default());
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        let session = mgr.get_session(&id).unwrap();
        let log = session.agent_message_log();
        log.append(&crate::agent::message::AgentMessage::user("hello"))
            .unwrap();
        log.write(&crate::agent::storage::HistoryWrite::RunEnded {
            run: crate::agent::runtime::RunEnded {
                outcome: crate::agent::runtime::RunOutcome::Failed,
                error: Some("boom".into()),
                at: "2026-11-12T00:00:00Z".into(),
            },
        })
        .unwrap();

        let snapshot = mgr
            .agent_snapshot(&id, "main", None, 20)
            .await
            .expect("main snapshot");
        assert_eq!(snapshot.history.entries.len(), 2);
        assert_eq!(
            snapshot.last_run.unwrap().outcome,
            crate::agent::runtime::RunOutcome::Failed
        );
    }

    // ─── 任务行的顺序与字段 ────────────────────────────────────

    use super::{order_task_rows, task_row};

    fn task(
        id: &str,
        status: wem_agent_core::agent::background::BackgroundStatus,
        started: &str,
        updated: &str,
    ) -> Arc<wem_agent_core::agent::background::BackgroundTask> {
        Arc::new(wem_agent_core::agent::background::BackgroundTask {
            id: id.into(),
            agent_id: "main".into(),
            kind: wem_agent_core::agent::background::BackgroundKind::background_command(),
            summary: format!("cmd {id}"),
            status,
            output: None,
            stop: None,
            started_at: started.into(),
            updated_at: updated.into(),
        })
    }

    /// 任务行：活跃行有时间戳、终态字段为空；终态行三个都有且退出码取 Done 的 exit。
    /// 顺序：活跃在前，终态按完成时间倒序跟在后面
    #[test]
    fn task_rows_carry_started_and_settled_facts() {
        use wem_agent_core::agent::background::BackgroundStatus;
        let running = task(
            "r",
            BackgroundStatus::Running,
            "2026-12-15T10:00:00Z",
            "2026-12-15T10:00:00Z",
        );
        let older = task(
            "old",
            BackgroundStatus::Done { exit: Some(3) },
            "2026-12-15T08:00:00Z",
            "2026-12-15T08:30:00Z",
        );
        let newer = task(
            "new",
            BackgroundStatus::Done { exit: Some(0) },
            "2026-12-15T09:00:00Z",
            "2026-12-15T09:30:00Z",
        );

        let ordered = order_task_rows(vec![older.clone(), running.clone(), newer.clone()]);
        assert_eq!(
            ordered.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
            vec!["r", "new", "old"],
            "活跃在前，终态按完成时间倒序"
        );

        let run_row = task_row(&running);
        assert_eq!(run_row.started_at.as_deref(), Some("2026-12-15T10:00:00Z"));
        assert_eq!(run_row.finished_at, None, "还在跑：没有完成时间");
        assert_eq!(run_row.exit_code, None, "还在跑：没有退出码");

        let done_row = task_row(&older);
        assert_eq!(done_row.started_at.as_deref(), Some("2026-12-15T08:00:00Z"));
        assert_eq!(
            done_row.finished_at.as_deref(),
            Some("2026-12-15T08:30:00Z")
        );
        assert_eq!(done_row.exit_code, Some(3));
        assert_eq!(done_row.status, super::RosterStatus::Done);
        assert_eq!(run_row.status, super::RosterStatus::Running);
    }

    /// 状态映射覆盖五种登记状态（整个仓库唯一的那份 match）
    #[test]
    fn task_status_maps_every_background_status() {
        use super::{RosterStatus, task_status};
        use wem_agent_core::agent::background::{BackgroundFailureReason, BackgroundStatus};
        assert_eq!(
            task_status(&BackgroundStatus::Running),
            RosterStatus::Running
        );
        assert_eq!(
            task_status(&BackgroundStatus::Done { exit: Some(0) }),
            RosterStatus::Done
        );
        assert_eq!(
            task_status(&BackgroundStatus::Failed(BackgroundFailureReason::command(
                "boom"
            ))),
            RosterStatus::Failed
        );
        assert_eq!(
            task_status(&BackgroundStatus::Cancelled),
            RosterStatus::Cancelled
        );
        assert_eq!(
            task_status(&BackgroundStatus::TimedOut),
            RosterStatus::TimedOut
        );
    }

    /// 名册行带上生效的思考档与装配自检的发现：目录解得出模型、只有工作目录不存在 →
    /// 主 agent 那一行一条工作目录的 Warning（对话照常，工具第一次调用才碰壁）；
    /// 任务行与还没派子 agent 的子表不带自检
    #[tokio::test]
    async fn a_roster_row_carries_the_assembly_findings() {
        use crate::agent::catalog::declaration::EndpointInfo;
        use crate::agent::catalog::model_settings::ModelSettings;
        use crate::agent::catalog::snapshot::CatalogSnapshot;
        use crate::agent::sessions::registry::SessionRegistry;
        use crate::agent::sessions::settings::SessionSettings;
        use wem_provider::ModelApiKind;

        let data_root = tempfile::tempdir().expect("系统临时目录不可用");
        // 模型声明支持 medium / high（不含 low）：全局默认 medium 落在支持集里，
        // 会话要 low 才会被夹
        let mut glm = EndpointInfo::new("glm", "https://api.example.com/v1", ModelApiKind::Chat)
            .key("sk-inline".to_string())
            .model("glm-5.3", 128_000, 8_192);
        // model() 刚写入了完整的能力声明，取得到
        glm.models[0]
            .capabilities
            .as_mut()
            .expect("model() 写入了完整能力")
            .thinking_levels = vec![Medium, High];
        let catalog = CatalogSnapshot::build(&ModelSettings {
            model: "glm/glm-5.3".to_string(),
            endpoints: vec![glm],
            ..ModelSettings::default()
        })
        .expect("测试目录应能建出来");
        let mgr = SessionRegistry::with_db(
            crate::repo::init_memory_db(),
            catalog,
            SessionSettings::default(),
            crate::agent::tools::ToolRegistry::new(),
            data_root.path(),
            &data_root.path().join("assistant"),
        );
        let missing = data_root.path().join("not-there");
        let id = mgr
            .create_session(AgentRecord {
                settings: SessionAgentSettings {
                    model: "glm-5.3".to_string(),
                    ..Default::default()
                },
                birth: BirthRecord {
                    working_dir: missing.clone(),
                    ..Default::default()
                },
            })
            .expect("create session");

        let session = mgr.get_session(&id).expect("会话在表里");
        let roster = session.roster().await;
        let readiness = &roster.main_agent.readiness;
        assert_eq!(readiness.len(), 1, "{readiness:?}");
        assert_eq!(readiness[0].level, crate::agent::assembly::Level::Warning);
        assert!(
            readiness[0]
                .message
                .contains(&missing.display().to_string()),
            "{readiness:?}"
        );
        // 档位是合流之后的样子：没设会话档就是全局默认 medium，模型声明支持它
        assert_eq!(roster.main_agent.model, "glm-5.3");
        assert_eq!(
            roster.main_agent.thinking,
            EffectiveThinking {
                requested: Medium,
                level: Medium,
                layer: ThinkingLayer::Global
            }
        );
        assert!(!roster.main_agent.thinking.is_clamped());
        assert_eq!(
            roster.main_agent.thinking_levels,
            vec![Off, Medium, High],
            "能选的档：关闭加上模型声明支持的"
        );
        assert!(roster.sub_agents.iter().all(|row| row.readiness.is_empty()));
        assert!(
            roster.tasks.iter().all(|row| row.readiness.is_empty()),
            "任务行不装 agent，自检恒空"
        );

        // 设了会话档：名册行跟着变，并且推一次元数据（界面不用等下一轮）
        let mut metadata = session.subscribe_metadata();
        session.set_thinking(Some(High)).await.expect("设档");
        metadata
            .try_recv()
            .expect("设档要推一次元数据，名册才跟得上");
        let roster = session.roster().await;
        assert_eq!(
            roster.main_agent.thinking,
            EffectiveThinking {
                requested: High,
                level: High,
                layer: ThinkingLayer::Session
            }
        );
        // 会话要 low，模型不支持：夹到 medium 并标出来，不静默换成别的档
        session.set_thinking(Some(Low)).await.expect("设档");
        let roster = session.roster().await;
        assert_eq!(
            roster.main_agent.thinking,
            EffectiveThinking {
                requested: Low,
                level: Medium,
                layer: ThinkingLayer::Session
            }
        );
        assert!(roster.main_agent.thinking.is_clamped());

        // 任务行不跑模型：档位如实记 off，能选的只有 off
        assert!(
            roster.tasks.iter().all(|row| {
                row.thinking
                    == EffectiveThinking {
                        requested: Off,
                        level: Off,
                        layer: ThinkingLayer::Global,
                    }
                    && row.thinking_levels == [Off]
            }),
            "任务行不跑模型"
        );
    }
}

/// 名册里的任务行顺序：活跃在前（按起跑时间），终态按完成时间倒序跟在后面。
/// 终态行的条数上限就是登记表自己的（`settle::MAX_TERMINAL_TASKS`，
/// `prune` 时早把更旧的淘汰了），这里不另造一个 N
fn order_task_rows(
    mut rows: Vec<Arc<wem_agent_core::agent::background::BackgroundTask>>,
) -> Vec<Arc<wem_agent_core::agent::background::BackgroundTask>> {
    rows.sort_by(|a, b| {
        let (a_terminal, b_terminal) = (a.status.is_terminal(), b.status.is_terminal());
        a_terminal.cmp(&b_terminal).then_with(|| {
            if a_terminal {
                b.updated_at.cmp(&a.updated_at)
            } else {
                a.started_at.cmp(&b.started_at)
            }
        })
    });
    rows
}

/// 一条任务行：时间戳与退出码都从登记行来（主/子 agent 行没有这些）
fn task_row(r: &wem_agent_core::agent::background::BackgroundTask) -> RosterEntry {
    RosterEntry {
        status: task_status(&r.status),
        id: r.id.clone(),
        agent_id: Some(r.agent_id.clone()),
        // 名字是域（shell / 来源 id），摘要是这条命令本身；
        // 内部 kind（background-command）不进界面文案
        name: r.kind.display_name(),
        summary: r.summary.clone(),
        // 后台命令不跑模型：这里是「这一行没有模型」的如实留空
        model: String::new(),
        thinking: EffectiveThinking {
            requested: ThinkingLevel::Off,
            level: ThinkingLevel::Off,
            layer: ThinkingLayer::Global,
        },
        thinking_levels: vec![ThinkingLevel::Off],
        running_tasks: 0,
        started_at: Some(r.started_at.clone()),
        // 终态时间取 updated_at：进终态那一刻它就被写成完成时间
        finished_at: r.status.is_terminal().then(|| r.updated_at.clone()),
        exit_code: match r.status {
            wem_agent_core::agent::background::BackgroundStatus::Done { exit } => exit,
            _ => None,
        },
        readiness: Vec::new(),
    }
}
