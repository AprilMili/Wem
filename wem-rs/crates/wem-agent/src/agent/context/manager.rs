//! DefaultContextManager — 内核 ContextManager 的实现：每个 Agent 的上下文状态所有者。
//!
//! 它持有 MessageView、用量状态和压缩状态，并在每个 Step 前产出 ModelContext。
//! 异步准备工作在 assembly::pipeline，纯组装在内核的 agent::context::request_composer，
//! 摘要生成在 compaction::compact，估算和对账在内核的 agent::context::usage_metering。
//!
//! 锁是自己的（原 AgentRuntime 外部那把挪进实现）：trait 方法都是 &self，
//! 各自拿锁；后台摘要任务经出生时留下的自我弱引用写回。

use std::sync::{Arc, Weak};

use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::agent::catalog::snapshot::{CatalogHandle, load as load_catalog};
use crate::agent::message::AgentMessage;
use crate::agent::runtime::{
    AssembleRequest, Assembled, AssemblyMode, CompactMode, CompactStatus, CompactionHistory,
    CompactionReason, ContextHandle, ContextManager, ContextManagerConfig, ContextManagerFactory,
    ContextManagerInit, ContextReport, ContextShared, EnvironmentSnapshot, ModelContext, Prompt,
    PromptText, ReportInput, SystemSource, UsageSamples,
};
use wem_agent_core::agent::context::{ContextUsage, MessageFold, MessageView};
use wem_agent_core::agent::runtime::{ContextEntry, RecorderBoundary, RunRecorder};
use wem_agent_core::agent::tools::AgentToolSet;
use wem_agent_core::model::ModelApi;
use wem_agent_core::model::vocabulary::Usage;

use super::assembly::{folder_doc, pipeline};
use super::compaction::compact::{self, SummaryRequest};
use super::compaction::decide;
use super::probe::EnvironmentProbe;

/// 上下文管理的长生命周期依赖（每个 agent 一份）：文案、探针、配置快照与
/// 上下文管理器的配置。它同时是出生入口——born 按内核的出生输入与共享句柄
/// 造一个新的管理器（共享句柄）
#[derive(Clone)]
pub(crate) struct ContextManagerDeps {
    /// 模型可见文案的出口（与组件集的 prompt 同一份 Arc 的克隆，不另找来源）
    pub(crate) prompt: Arc<dyn Prompt>,
    /// 环境探针：仓库根 / 文件夹名 / git 状态从哪来（业务对本机的约定）
    pub(crate) probe: Arc<dyn EnvironmentProbe>,
    /// 全局配置快照：压缩用哪个模型接口用时读，热重载即生效
    pub(crate) catalog: CatalogHandle,
    /// 上下文管理器的配置（[agent].context）：出生时给一份，热重载经 reconfigure 推
    pub(crate) config: ContextManagerConfig,
}

impl ContextManagerDeps {
    /// 出生。Arc::new_cyclic 留下自我弱引用：后台摘要任务完成时要写回来，
    /// 而管理器在 Arc 里出生，拿不到自己的 Arc，只能在出生时留下
    pub(crate) fn born(
        self,
        init: ContextManagerInit,
        shared: ContextShared,
    ) -> Arc<DefaultContextManager> {
        let ContextManagerDeps {
            prompt,
            probe,
            catalog,
            config,
        } = self;
        Arc::new_cyclic(|me| DefaultContextManager {
            me: me.clone(),
            state: Mutex::new(ContextState::new(
                init,
                prompt,
                probe,
                shared.recorder,
                config,
            )),
            catalog,
        })
    }
}

impl ContextManagerFactory for ContextManagerDeps {
    /// 内核要的出生工厂：这份依赖自己知道本产品怎么造管理器
    ///（文案、探针、配置快照、上下文管理器的配置都是本产品的约定）
    fn create(&self, init: ContextManagerInit, shared: ContextShared) -> ContextHandle {
        self.clone().born(init, shared)
    }
}

/// 上下文管理器（内核 ContextManager 的实现）。
/// 可变状态都在 ContextState：每个 agent 出生时各造一份
pub(crate) struct DefaultContextManager {
    /// 全部可变状态在这一把锁里（组装含 provider 长 await，其余调用排队等待）
    state: Mutex<ContextState>,
    /// 自己的弱引用：后台摘要任务经它写回结果
    me: Weak<Self>,
    /// 全局配置快照：触发压缩时读「压缩用哪个模型接口」
    catalog: CatalogHandle,
}

/// 上下文管理的全部可变状态（锁里的那一份）。
/// MessageView 是历史重放出的有效消息；环境更新、system 和工具声明在组装
/// ModelContext 时现场合成
pub(super) struct ContextState {
    /// 上下文管理器的配置：压缩判据与环境层开关读它。出生时随工厂给，热重载换
    config: ContextManagerConfig,
    /// 最近一次组装请求带来的额度：压缩线、热区、快照分母与填账上限都按它算
    ///（换模型时经 set_budget 先推进来，不等下一次组装）
    context_budget_tokens: u32,
    usage: ContextUsage,
    compact_state: CompactState,
    /// 这个进程内的压缩历史（报告的 history 从它读）
    history: CompactionHistory,
    /// 视图里那条摘要顶替的条数：视图里没有摘要、或重放带来的摘要不知道时为 None
    summary_covered: Option<usize>,
    /// 最近一次 Step 组装的报告：查询口（report）的快路径。组装之后账的结构变过
    ///（整表替换、清空、压缩、换额度、换配置、后台压缩起跑或收尾）就作废，查询时
    /// 现算；追加消息与计量校准不作废它——追加的内容下一步才发给模型，报告说的
    /// 就是「上一步发出去的那份」
    report: Option<ContextReport>,
    /// 最近一次组装请求（Step 或预览）：现算时的输入。用户上下文、名册、工具面
    /// 只在组装时进管理器，组装之间变了要等下一次组装才进报告（预览按当前输入算）
    last_request: Option<AssembleRequest>,
    /// 内存工作视图：由事件流恢复，后续接收追加与压缩折叠。
    message_view: MessageView,
    /// 上一轮环境快照（变化检测 → <environment-update> 注入）
    last_environment: Option<EnvironmentSnapshot>,
    /// 环境基线建立时刻：system 尾部那份快照只在首次/重建时生成。
    /// 易变项（git 状态、IDE 上下文）若每次变动都折回前缀，整段 prompt cache 就永远命中不了。
    /// 变化走尾部注入，只有长时间空闲后才重建基线
    env_baselined_at: Option<std::time::Instant>,
    /// 强制下次组装重建环境基线（压缩后置位：旧基线描述的是压缩前那份历史）
    env_rebaseline_pending: bool,
    /// 文件夹说明书（AGENTS.md 系列）缓存：会话首个 step 加载一次，
    /// 之后组装热路径不再做文件 IO（说明书在会话期视作稳定）
    folder_doc: Option<String>,

    /// 最近一次组装看到的模型名。模型切换会废弃旧摘要任务。
    turn_model: Option<String>,
    /// system 里那份工具指南（首次组装时冻结）。指南是纯文本、属于缓存前缀，
    /// 运行中新增工具就重写它等于让整段 prompt cache 作废。工具声明本身
    /// （Provider 的 tools 参数）不冻结：新工具立即补进去，模型马上能调用，
    /// 指南文字等压缩（本来就要重写上下文）或重启时再归拢
    guide_tools: Option<AgentToolSet>,
    /// 模型可见文案的出口（构造时从 deps 克隆；system 段、折叠摘要、摘要指令都从这里取）
    prompt: Arc<dyn Prompt>,
    /// 环境探针（构造时从 deps 克隆）
    probe: Arc<dyn EnvironmentProbe>,
    /// 记录出口（出生时内核从组件集里交来，与循环写消息记录的是同一个实例）：
    /// 边界经它写消息记录，唯一写路径
    recorder: Arc<dyn RunRecorder>,
    /// 作用域级取消令牌（构造时从 deps 克隆）：后台摘要任务挂它
    scope_cancel: CancellationToken,
}

/// 后台压缩的状态（后台预备 + Step 边界替换；全部内存态，不持久化——
/// boundary 写日志才是持久事实，这里只管「跑没跑、有没有就绪结果」）
#[derive(Default)]
struct CompactState {
    /// 压缩代际。新任务、清空、回退、模型/策略切换都会推进它；
    /// 迟到的旧任务即使成功，也不能写入新代际的待应用槽。每次折叠也推进它——
    /// 快照是折叠前那份的摘要，折叠之后就不能再落地。
    generation: u64,
    /// 后台摘要任务进行中的任务 ID（触发去重：进行中不再起第二个）。
    in_flight: Option<u64>,
    /// 待应用：摘要完成，等下一个 assemble 开头（step 边界）消费。
    /// 摘要结果不能在完成时刻直接写日志——配对不变量要求 boundary 只落在
    /// tool_use↔tool_result 配对完整边界，step 开始处天然安全
    pending: Option<PendingCompact>,
    /// 连续压不动计数：应用压缩后用量仍超压缩线（compact_threshold）则 +1，低于则清零；
    /// 达到 compact_max_retries 后不再自动触发（警告已发，需换更大预算模型）
    no_progress: usize,
    /// 压不动警告待发（达上限时置位，loop 组装后取走广播一次）
    stalled: bool,
    /// 机械压缩压不住时的后台摘要请求（连同当次请求的前缀，assemble 置位，
    /// loop 取走去 spawn）
    summary_request: Option<compact::SummaryRequest>,
}

/// 已生成、待 step 边界应用的压缩结果。任务 ID 与结果绑定，
/// 消费时再与当前代际核对，避免旧任务覆盖清空/回退后的状态。
struct PendingCompact {
    job_id: u64,
    fold: MessageFold,
}

/// 环境快照比对结果（ContextState::observe_environment 的返回值）
pub(super) enum EnvironmentDelta {
    /// 首次见到环境，或到了重建时机（压缩后 / 长时间空闲）：
    /// 调用方把快照段拼进 system 尾部——这是唯一会动前缀的路径
    First,
    /// 环境变了：调用方把 update 文本注入消息流（不落消息记录）
    Changed(String),
    /// 没变：什么都不做
    Unchanged,
}

/// 环境基线重建间隔：空闲超过这么久才把当前环境重折回前缀。
/// 太短等于没优化（频繁动前缀 = cache 永远不命中），太长则前缀里的
/// git 分支 / 工作目录状态太陈旧；半小时是「会话里通常已换过好几轮上下文」的量级
const ENV_REBASELINE_AFTER: std::time::Duration = std::time::Duration::from_secs(30 * 60);

impl ContextState {
    /// 出生（生产路径走 ContextManagerDeps::born；直接构造用于测试）
    pub(crate) fn new(
        init: ContextManagerInit,
        prompt: Arc<dyn Prompt>,
        probe: Arc<dyn EnvironmentProbe>,
        recorder: Arc<dyn RunRecorder>,
        config: ContextManagerConfig,
    ) -> Self {
        let mut state = Self {
            config,
            context_budget_tokens: 0,
            usage: ContextUsage::default(),
            compact_state: CompactState::default(),
            history: CompactionHistory::default(),
            summary_covered: None,
            report: None,
            last_request: None,
            message_view: MessageView::new(),
            last_environment: None,
            env_baselined_at: None,
            env_rebaseline_pending: false,
            folder_doc: None,

            turn_model: None,
            guide_tools: None,
            prompt,
            probe,
            recorder,
            scope_cancel: init.scope_cancel,
        };
        state.set_messages(init.initial_context);
        state
    }

    pub(super) fn prompt(&self) -> &Arc<dyn Prompt> {
        &self.prompt
    }

    pub(super) fn probe(&self) -> &Arc<dyn EnvironmentProbe> {
        &self.probe
    }

    /// 文件夹说明书（首个 step 加载一次并缓存；无文件时为空串）。
    /// pipeline 组装时调用，注入 system 静态段尾部
    pub(super) async fn folder_doc(&mut self, working_dir: &std::path::Path) -> &str {
        if self.folder_doc.is_none() {
            self.folder_doc =
                Some(folder_doc::load(working_dir, &self.probe, self.prompt.as_ref()).await);
        }
        self.folder_doc.as_deref().unwrap_or("")
    }

    // ─── MessageView 的维护（持久消息记录 + 内存派生视图）───────────────

    /// 追加一条消息（用户输入 / 工具结果 / 助手回复）。
    /// 写日志由调用方经 persist 完成（消息记录唯一写路径），本方法只动内存上下文
    pub(super) fn append_message(&mut self, message: AgentMessage) {
        self.message_view.append(message);
    }

    /// 恢复时整表替换（effective_messages 的重放产物喂进来）
    pub(super) fn set_messages(&mut self, messages: Vec<AgentMessage>) {
        self.message_view.set(messages);
        self.usage.reset_anchor();
        self.usage.reestimate_view(self.message_view.as_slice());
        // 重放带来的摘要不知道顶替了几条：报告如实说不知道
        self.summary_covered = None;
    }

    /// 有效消息列表（pipeline 组装读；消息全程带来源）
    pub(super) fn messages(&self) -> &[AgentMessage] {
        self.message_view.as_slice()
    }

    /// 应用一次折叠：过期就整笔丢弃（消息记录与视图都不动），否则先记边界再折视图。
    /// 返回 false = 这份结果过期，没应用。
    ///
    /// 过期（快照比当前视图长 = 期间发生过别的折叠，如窗口上限的同步兜底先落地）
    /// 必须在写消息记录之前判：消息记录是历史事实、视图是它的派生，写了一条「取代到
    /// 第 N 条」却折不动视图，两边从此不同源——恢复时以消息记录为准，会得到一份
    /// 和内存不一致的上下文，没有任何消费者修得回来。所以这里只允许「要么都
    /// 写、要么都不写」，判据只此一处
    pub(super) async fn apply_compact(
        &mut self,
        fold: MessageFold,
        reason: CompactionReason,
    ) -> Result<bool, String> {
        if !self.message_view.accepts(fold.snapshot_len) {
            tracing::warn!(
                snapshot_len = fold.snapshot_len,
                current_len = self.messages().len(),
                "压缩结果已过期（快照之后发生过其他折叠），丢弃：消息记录与视图都不动"
            );
            return Ok(false);
        }
        // 过期判过才记历史：丢了的结果不算压过
        self.history.folded_messages += fold.replaced;
        self.history.summaries += 1;
        self.history.last = Some(reason);
        self.summary_covered = Some(fold.replaced);
        self.recorder
            .boundary(RecorderBoundary::Compact {
                summary: fold.summary.clone(),
                replaced_messages: fold.replaced,
            })
            .await
            .map_err(|error| error.to_string())?;
        self.message_view.fold(fold);
        // 折叠换了视图：按折叠前那份快照做的摘要在折叠之后就不能再落地。代际推进
        // 一笔作废它们——只比快照长度不够，视图折叠后又长回原长度时，replaced 这个
        // 下标指向的是另一段消息
        self.compact_state.generation += 1;
        // 视图换了：锚点作废，并立刻按新视图重算。
        // 只作废不重算是错的。
        // 「占了多少」会继续返回折叠前的估算，直到下一次组装
        // （手动 /compact 之后没人补这一步，界面上就永远不降，压缩看起来白做了）
        self.usage.reset_anchor();
        self.usage.reestimate_view(self.message_view.as_slice());
        Ok(true)
    }

    /// 计量校准：provider 返回真实 usage 时对账（估算漂移纠正）
    pub(super) fn calibrate(&mut self, usage: Usage) {
        self.usage.calibrate(
            usage.input_tokens,
            usage.output_tokens,
            usage.cached_input_tokens,
            usage.cache_creation_input_tokens,
            self.context_budget_tokens,
        );
    }

    /// 计量快照：报告的原料（占用、分账、后台压缩状态都从它取），不直接出线
    pub(super) fn snapshot(&self) -> UsageSamples {
        self.usage
            .snapshot(self.context_budget_tokens, self.compact_status())
    }

    /// 记账填满（超窗兜底：provider 报告超长后由 loop 调用，见 usage.rs 的同名方法）
    pub(super) fn usage_fill_to_max(&mut self) {
        self.usage.fill_to_max(self.context_budget_tokens);
    }

    /// 把一份组装产物记进计量，返回「占了多少」——压缩决策、状态栏、/status
    /// 读的都是这一个数。先记再读，读回来的才不会落后于刚组装好的视图
    pub(super) fn reestimate(&mut self, context: &ModelContext) -> u32 {
        self.usage.reestimate_entries(context);
        self.usage.used()
    }

    // ─── 后台压缩（后台预备 + Step 边界替换）────────────────────

    /// 机械压缩压不住：请 loop 起一次后台摘要（本步照发，结果下一步边界接上）。
    /// 连当前请求的前缀一起交出去——摘要请求复用它，缓存才命中
    pub(super) fn request_summary(&mut self, request: compact::SummaryRequest) {
        self.compact_state.summary_request = Some(request);
    }

    /// 后台摘要此刻能不能起。判据住在这里（状态在手），由压缩决策消费——
    /// 不先判就请求的话，超额的只能在取走时悄悄丢掉，管线却以为挂上了
    pub(super) fn summary_gate(&self) -> decide::SummaryGate {
        if self.compact_state.in_flight.is_some() || self.compact_state.pending.is_some() {
            return decide::SummaryGate::Busy;
        }
        if self.compact_state.no_progress >= self.config.compact_max_retries {
            return decide::SummaryGate::Exhausted;
        }
        decide::SummaryGate::Allowed
    }

    /// 取走「需要后台摘要」请求（能不能起已由 summary_gate 判过，这里只做交接）
    pub(super) fn take_summary_request(&mut self) -> Option<compact::SummaryRequest> {
        self.compact_state.summary_request.take()
    }

    /// 后台任务起跑（spawn 前置位；完成或失败都会复位 in_flight）。
    /// 返回本次任务 ID，完成回调必须带同一个 ID 才能写入待应用槽。
    pub(super) fn mark_compact_started(&mut self) -> u64 {
        self.compact_state.generation += 1;
        let job_id = self.compact_state.generation;
        self.compact_state.in_flight = Some(job_id);
        job_id
    }

    /// 后台摘要成功：只有当前代际的在途任务才能进入待应用槽。
    /// 返回 false 表示结果已因清空、回退、模型/策略切换、别的折叠或其他任务而失效——
    /// 在途位照样复位：任务已经结束，占着它闸门就永久停在 Busy
    pub(super) fn mark_compact_done(&mut self, job_id: u64, fold: MessageFold) -> bool {
        if self.compact_state.in_flight != Some(job_id) {
            return false;
        }
        self.compact_state.in_flight = None;
        if self.compact_state.generation != job_id {
            return false;
        }
        self.compact_state.pending = Some(PendingCompact { job_id, fold });
        true
    }

    /// 后台摘要失败：只复位同一任务；旧任务的迟到失败不能清掉新任务。
    pub(super) fn mark_compact_failed(&mut self, job_id: u64) {
        if self.compact_state.in_flight == Some(job_id) {
            self.compact_state.in_flight = None;
        }
    }

    /// 取待应用结果（assemble 开头调用，取出即消费）。代际不一致的结果
    /// 直接丢弃，避免状态重置后又把旧摘要应用回来。
    pub(super) fn take_pending_compact(&mut self) -> Option<MessageFold> {
        let pending = self.compact_state.pending.take()?;
        (pending.job_id == self.compact_state.generation).then_some(pending.fold)
    }

    /// 压缩状态（快照携带 → Usage 事件 → 状态栏轻量标记）
    pub(super) fn compact_status(&self) -> CompactStatus {
        if self.compact_state.in_flight.is_some() {
            CompactStatus::Running
        } else if self.compact_state.pending.is_some() {
            CompactStatus::Pending
        } else {
            CompactStatus::Idle
        }
    }

    /// 记录一次压缩应用后的效果（应用发生的那个 assemble 末尾、reestimate 之后调用）：
    /// 仍超压缩线 = 压不动（+1），低于则清零。达上限时置警告标记
    /// （此后 summary_gate 给 Exhausted，标记进报告的 warnings，循环只在变化时广播）
    pub(super) fn record_compact_effect(&mut self) {
        // 占用从唯一出口读：这里判的是「压完还超线吗」，与 decide 用同一个数
        let used = self.usage.used();
        if decide::over_line(used, self.context_budget_tokens, &self.config) {
            self.compact_state.no_progress += 1;
            if self.compact_state.no_progress >= self.config.compact_max_retries {
                self.compact_state.stalled = true;
            }
        } else {
            self.compact_state.no_progress = 0;
        }
    }

    /// 压不动已达上限：每份报告都带着这条警告，循环只在它第一次出现时广播
    pub(super) fn compact_stalled(&self) -> bool {
        self.compact_state.stalled
    }

    pub(super) fn config(&self) -> &ContextManagerConfig {
        &self.config
    }

    /// 这个进程内的压缩历史（报告的 history）
    pub(super) fn history(&self) -> CompactionHistory {
        self.history
    }

    /// 视图里那条摘要顶替了几条（不知道时为 None）
    pub(super) fn summary_covered(&self) -> Option<usize> {
        self.summary_covered
    }

    pub(super) fn context_budget_tokens(&self) -> u32 {
        self.context_budget_tokens
    }

    /// system 里工具指南所依据的工具集：首次组装时冻结，此后一直用它生成
    /// 指南文字，保证 system 逐字节不变
    pub(super) fn guide_tools(&mut self, latest: &AgentToolSet) -> AgentToolSet {
        self.guide_tools
            .get_or_insert_with(|| latest.clone())
            .clone()
    }

    /// 只读版本（预览用）：还没冻结过就按最新算，不改状态
    pub(super) fn frozen_guide_tools(&self) -> Option<&AgentToolSet> {
        self.guide_tools.as_ref()
    }

    /// 压缩是「可以动前缀」的时机：把指南换成最新工具集，下次组装生成与当前
    /// 工具面一致的说明
    pub(super) fn refresh_guide_tools(&mut self, latest: &AgentToolSet) {
        self.guide_tools = Some(latest.clone());
    }

    /// 记下本步的额度（模型由 observe_model 记）。
    /// 上下文额度变了压缩线与热区也跟着变，旧代际的待应用压缩结果是按另一个额度
    /// 压的，必须整组作废
    pub(super) fn observe_budget(&mut self, context_budget_tokens: u32) {
        if context_budget_tokens != self.context_budget_tokens {
            self.context_budget_tokens = context_budget_tokens;
            self.invalidate_compact();
        }
    }

    /// 每个 Step 组装前记录当前模型。模型名变化时，旧快照的压缩结果已经不再属于
    /// 新运行配置，必须整组作废（配置的变化走 reconfigure，那里作废）
    pub(super) fn observe_model(&mut self, model: &str) {
        let model_changed = self
            .turn_model
            .as_deref()
            .is_some_and(|current| current != model);

        if model_changed {
            self.invalidate_compact();
        }
        self.turn_model = Some(model.to_string());
    }

    /// 热重载推来的配置。线、尾部、上限换了就是另一套判据：在途与待应用的结果是
    /// 按旧线压的，整组作废；环境开关变了，下次组装重建环境基线（基线描述的是
    /// 开关另一侧的上下文）。同一份配置再推一次什么都不动
    pub(super) fn reconfigure(&mut self, config: ContextManagerConfig) {
        if config == self.config {
            return;
        }
        let environment_switched = config.include_environment != self.config.include_environment;
        self.config = config;
        self.invalidate_compact();
        if environment_switched {
            self.env_rebaseline_pending = true;
        }
    }

    /// 作废所有在途/待应用/挂起的压缩。代际单调推进，不能归零，
    /// 否则旧任务 ID 可能在新状态里重新变得“有效”。
    /// 挂起的请求一起丢掉：它带着旧 system 与工具定义，前缀换了就是另一份请求
    pub(super) fn invalidate_compact(&mut self) {
        self.compact_state.generation += 1;
        self.compact_state.in_flight = None;
        self.compact_state.pending = None;
        self.compact_state.summary_request = None;
        self.compact_state.no_progress = 0;
        self.compact_state.stalled = false;
    }

    /// 对话清空（/clear）：内存上下文、计量、压缩状态、待注入队列一起归零。
    /// policy / 额度 / folder_doc 留着——它们是会话属性（模型、预算、文件夹
    /// 说明书），清空的是对话，不是会话。环境基线也留着，省得清空后第一次组装
    /// 又把环境快照拼进 system 尾部
    pub(super) fn clear_conversation(&mut self) {
        self.message_view.clear();
        self.summary_covered = None;
        self.usage = ContextUsage::default();
        let next_generation = self.compact_state.generation + 1;
        self.compact_state = CompactState {
            generation: next_generation,
            ..CompactState::default()
        };
    }

    /// 环境快照比对（pipeline 每步调一次）：首次建基线、变了给注入文本、
    /// 没变什么都不做。
    ///
    /// 基线必须在这里建立，调用方不该先问 has_environment_baseline 再决定
    /// 走哪条路：基线只在 diff 分支里赋值，那样基线永远不存在，每步都把
    /// 当前环境重拼进 system 尾部（system 是整段请求的字节前缀，尾部一变
    /// 后面所有历史的缓存全废）。状态机收进这一个方法，调用方没法写错
    pub(super) fn observe_environment(&mut self, next: &EnvironmentSnapshot) -> EnvironmentDelta {
        if self.environment_baseline_due() {
            self.last_environment = Some(next.clone());
            self.env_baselined_at = Some(std::time::Instant::now());
            self.env_rebaseline_pending = false;
            return EnvironmentDelta::First;
        }
        let delta = self.environment_delta(next);
        if matches!(delta, EnvironmentDelta::Changed(_)) {
            self.last_environment = Some(next.clone());
        }
        delta
    }

    /// 与基线的比对：变了给注入文本，没变什么都不做。基线的存在与时效由
    /// environment_baseline_due 判——真实组装与预览共用这一份比对，两处各写
    /// 一遍迟早分叉（预览那份的 None 分支就已经是另一个答案）
    fn environment_delta(&self, next: &EnvironmentSnapshot) -> EnvironmentDelta {
        match &self.last_environment {
            Some(prev) if prev != next => EnvironmentDelta::Changed(
                self.prompt
                    .text(PromptText::EnvironmentUpdate { snapshot: next }),
            ),
            _ => EnvironmentDelta::Unchanged,
        }
    }

    /// 强制下次组装重建环境基线（压缩后调用：前缀里那份快照描述的是
    /// 压缩前那份历史，留着就是陈旧信息）
    pub(super) fn mark_environment_stale(&mut self) {
        self.env_rebaseline_pending = true;
    }

    /// 基线是否该重建：从未建过、刚压缩过、长时间空闲过。
    /// 其余时候一律走尾部增量——前缀每变一次，后面所有历史都得重新缓存。
    /// 判据只此一份：真实组装与预览（/context）都用它，避免两处漂移
    fn environment_baseline_due(&self) -> bool {
        self.last_environment.is_none()
            || self.env_rebaseline_pending
            || self
                .env_baselined_at
                .is_some_and(|at| at.elapsed() >= ENV_REBASELINE_AFTER)
    }

    pub(super) fn preview_usage(
        &self,
        context: &ModelContext,
        context_budget_tokens: u32,
    ) -> UsageSamples {
        // 同一出口的克隆：预览问的是「下一步会占多少」，不能改真实状态。对账锚点
        // 留着：预览与报告查询说的是同一个量，校准过的数不能在预览里退回纯估算
        let mut state = self.usage.clone();
        state.reestimate_entries(context);
        state.snapshot(context_budget_tokens, self.compact_status())
    }

    // ─── 查询口（报告）────────────────────────────────────────

    /// 作废缓存的报告：账的结构变了，下一次查询现算
    pub(super) fn invalidate_report(&mut self) {
        self.report = None;
    }

    /// 换模型后的新额度（step 之外进来）：与组装请求带来的是同一个数，压缩判据与
    /// 报告的分母立刻按它算。没变就什么都不动
    pub(super) fn set_budget(&mut self, context_budget_tokens: u32) {
        if context_budget_tokens == self.context_budget_tokens {
            return;
        }
        self.observe_budget(context_budget_tokens);
        self.invalidate_report();
    }

    /// 此刻的报告：缓存有效就克隆，否则按预览口径现算一份 step 为 None 的报告
    ///（不改基线、不调模型）。现算的输入是最近一次组装请求，额度换成管理器此刻的
    pub(super) async fn current_report(&mut self) -> ContextReport {
        if let Some(report) = &self.report {
            return report.clone();
        }
        let Some(mut request) = self.last_request.clone() else {
            return self.bare_report();
        };
        request.context_budget_tokens = self.context_budget_tokens;
        match pipeline::assemble(self, request, AssemblyMode::Preview).await {
            Ok(assembled) => assembled.report,
            // 预览不压缩、不调模型，实现里没有失败路径；真到了这里按空账报，不让查询口 panic
            Err(error) => {
                tracing::error!(%error, "预览口径现算报告失败，按空账报");
                self.bare_report()
            }
        }
    }

    /// 从没组装过的账：只有消息（system、工具声明、环境项都还没组装），额度未知为 0
    fn bare_report(&self) -> ContextReport {
        let context = ModelContext {
            system: String::new(),
            tool_set: AgentToolSet::empty(),
            entries: self
                .messages()
                .iter()
                .cloned()
                .map(ContextEntry::Message)
                .collect(),
        };
        let usage = self.preview_usage(&context, self.context_budget_tokens);
        ContextReport::describe(ReportInput {
            step: None,
            usage: &usage,
            context: &context,
            system_source: SystemSource::Default,
            history: self.history,
            summary_covered: self.summary_covered,
            warnings: Vec::new(),
        })
    }

    pub(super) fn environment_delta_for_preview(
        &self,
        next: &EnvironmentSnapshot,
    ) -> EnvironmentDelta {
        if self.environment_baseline_due() {
            return EnvironmentDelta::First;
        }
        self.environment_delta(next)
    }
}

impl DefaultContextManager {
    /// 后台摘要任务的输入：当前有效消息与文案出口。快照后立即放锁，
    /// 摘要全程不持任何锁
    pub(super) async fn summary_snapshot(&self) -> (Vec<AgentMessage>, Arc<dyn Prompt>) {
        let state = self.state.lock().await;
        (state.messages().to_vec(), state.prompt().clone())
    }

    /// 取走「需要后台摘要」的请求并标记任务起跑。返回 None = 没有挂起的请求
    ///（能不能起已由压缩决策的闸门判过，这里只做交接）。任务体完成或失败
    /// 都会经 settle_summary 复位
    pub(super) async fn begin_summary_job(
        &self,
    ) -> Option<(SummaryRequest, u64, CancellationToken)> {
        let mut state = self.state.lock().await;
        let request = state.take_summary_request()?;
        // 压缩触发留痕（可观测 3.9）：前后用量事后从报告（report）可对
        let snap = state.snapshot();
        tracing::info!(used = snap.used, max = snap.max, "compact scheduled");
        let job_id = state.mark_compact_started();
        state.invalidate_report();
        let cancel = state.scope_cancel.clone();
        Some((request, job_id, cancel))
    }

    /// 后台摘要任务收尾：结果入待应用槽（只有当前代际的在途任务才能进入）；
    /// None = 失败或被取消，只复位同一任务
    pub(super) async fn settle_summary(&self, job_id: u64, fold: Option<MessageFold>) {
        let mut state = self.state.lock().await;
        state.invalidate_report();
        match fold {
            Some(fold) => {
                if !state.mark_compact_done(job_id, fold) {
                    tracing::debug!(job_id, "后台压缩结果已失效，丢弃");
                }
            }
            None => state.mark_compact_failed(job_id),
        }
    }
}

#[async_trait::async_trait]
impl ContextManager for DefaultContextManager {
    async fn append(&self, messages: Vec<AgentMessage>) {
        let mut state = self.state.lock().await;
        for message in messages {
            state.append_message(message);
        }
    }

    async fn replace_all(&self, messages: Vec<AgentMessage>) {
        let mut state = self.state.lock().await;
        state.set_messages(messages);
        state.invalidate_report();
    }

    async fn messages(&self) -> Vec<AgentMessage> {
        self.state.lock().await.messages().to_vec()
    }

    async fn clear(&self) {
        let mut state = self.state.lock().await;
        state.clear_conversation();
        state.invalidate_report();
    }

    async fn tagged(
        &self,
        kind: Option<&str>,
        key: Option<&str>,
    ) -> Vec<wem_agent_core::agent::runtime::TaggedMessage> {
        let state = self.state.lock().await;
        wem_agent_core::agent::runtime::collect_tagged(state.messages(), kind, key)
    }

    async fn assemble(
        &self,
        req: AssembleRequest,
        mode: AssemblyMode,
    ) -> Result<Assembled, String> {
        let mut state = self.state.lock().await;
        let is_step = matches!(mode, AssemblyMode::Step { .. });
        let assembled = pipeline::assemble(&mut state, req.clone(), mode).await?;
        // 两种模式都记下请求（现算的输入）；Step 的报告就是查询口的快路径
        state.last_request = Some(req);
        if is_step {
            state.report = Some(assembled.report.clone());
        }
        Ok(assembled)
    }

    async fn record_usage(&self, usage: Usage) {
        self.state.lock().await.calibrate(usage);
    }

    async fn set_budget(&self, context_budget_tokens: u32) {
        self.state.lock().await.set_budget(context_budget_tokens);
    }

    async fn report(&self) -> ContextReport {
        self.state.lock().await.current_report().await
    }

    async fn compact(&self, mode: CompactMode, run_api: Arc<dyn ModelApi>) -> Result<bool, String> {
        self.state.lock().await.invalidate_report();
        // 压缩这一路用哪个接口只此一处定：[agent].compaction.model 配了就用快照里
        // 造好的那份（接口与模型成对），没配才沿用本轮。三档共用它——用时读快照，
        // 热重载即生效
        let api = load_catalog(&self.catalog)
            .compaction_api
            .clone()
            .unwrap_or(run_api);
        match mode {
            CompactMode::Background => {
                self.trigger_background_compaction(api).await;
                Ok(false)
            }
            CompactMode::Immediate => self
                .compact_in_place(api.as_ref(), CompactionReason::Manual)
                .await
                .map(|()| true),
            CompactMode::Recover => Ok(self.recover_overflow(api.as_ref()).await),
        }
    }

    async fn reconfigure(&self, config: ContextManagerConfig) {
        let mut state = self.state.lock().await;
        state.reconfigure(config);
        state.invalidate_report();
    }
}

impl DefaultContextManager {
    /// 后台摘要：起了任务就返回，结果在下一个 step 边界应用
    async fn trigger_background_compaction(&self, api: Arc<dyn ModelApi>) {
        let Some(me) = self.me.upgrade() else {
            // 会话已销毁：没有可写回的对象，摘不起也不必摘
            return;
        };
        let Some((request, job_id, cancel)) = self.begin_summary_job().await else {
            return;
        };
        tokio::spawn(super::compaction::background::run(
            me,
            super::compaction::background::BackgroundCompactJob { api, cancel },
            request,
            job_id,
        ));
    }

    /// 同步压缩（手动 /compact 与超窗恢复共用），与后台压缩同一条路：
    /// 锁内快照 → 锁外摘要（最长 120 秒的模型调用，期间 usage / messages 照常可读）→
    /// 锁内带过期检查的提交。快照后视图变长（新消息进来）就不应用，报错不动记录
    async fn compact_in_place(
        &self,
        api: &dyn ModelApi,
        reason: CompactionReason,
    ) -> Result<(), String> {
        let (messages, keep_tail_messages, prompt) = {
            let mut state = self.state.lock().await;
            // 同步压缩也会改写视图：先推进代际，迟到的后台结果不得再落地
            state.invalidate_compact();
            let keep_tail_messages = state.config().compact_keep_tail;
            (
                state.messages().to_vec(),
                keep_tail_messages,
                state.prompt().clone(),
            )
        };
        let fold = compact::summarize(
            &messages,
            &SummaryRequest::bare(keep_tail_messages),
            api,
            prompt.as_ref(),
        )
        .await?;
        let mut state = self.state.lock().await;
        if state.apply_compact(fold, reason).await? {
            Ok(())
        } else {
            Err("摘要期间上下文有新消息，这次的摘要未应用；可重试".to_string())
        }
    }

    /// 超窗恢复：填账 → 就地压缩。账先填：摘要失败也不回滚，下次组装照样触线
    async fn recover_overflow(&self, api: &dyn ModelApi) -> bool {
        {
            let mut state = self.state.lock().await;
            // 模型接口报告超长说明真实用量已到边际，把账填满到窗口上限——
            // 重新组装时的触线判据（占用 = max(估算, 已用)）跟着顶到线上：这次压缩
            // 压得不够的话，下一次组装会再触线，而不是盲目重发
            state.usage_fill_to_max();
        }
        match self.compact_in_place(api, CompactionReason::Overflow).await {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(error = %e, "超窗恢复的压缩失败，放弃重发");
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::message::MessageKind;
    use crate::agent::runtime::{DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS, UserContext};
    use wem_agent_core::agent::runtime::ContextProjector;
    use wem_agent_core::agent::runtime::recorder::InMemoryRecorder;
    use wem_agent_core::agent::tools::ToolRegistry;

    /// 测试依赖：文案 / 探针替身 + 默认配置快照 + 默认的上下文管理器配置
    fn test_deps() -> ContextManagerDeps {
        ContextManagerDeps {
            prompt: Arc::new(crate::agent::prompt::DefaultPrompt),
            probe: Arc::new(crate::tests::TestProbe),
            catalog: crate::agent::catalog::snapshot::handle(Default::default()),
            config: ContextManagerConfig::default(),
        }
    }

    /// 出生时内核交来的共享句柄：测试用内存记录器（要看边界时按用例给）
    fn shared_with(recorder: Arc<InMemoryRecorder>) -> ContextShared {
        ContextShared { recorder }
    }

    fn init_with() -> ContextManagerInit {
        ContextManagerInit {
            initial_context: Vec::new(),
            scope_cancel: CancellationToken::new(),
        }
    }

    /// 测试不走组装请求：直接把本步的输入种进状态（额度固定 1000、模型名 model-a）
    fn cm_with(config: ContextManagerConfig) -> ContextState {
        let deps = test_deps();
        let ContextManagerDeps {
            prompt,
            probe,
            catalog: _,
            config: _,
        } = deps;
        let mut cm = ContextState::new(
            init_with(),
            prompt,
            probe,
            Arc::new(InMemoryRecorder::default()),
            config,
        );
        cm.observe_budget(1000);
        cm.observe_model("model-a");
        cm
    }

    /// 环境基线只在首次 / 压缩后 / 长时间空闲后重建：普通变动（git 状态、
    /// IDE 上下文）走尾部增量，前缀保持不动，prompt cache 才命中得了
    #[test]
    fn environment_baseline_rebuilds_only_on_demand() {
        fn env(git_dirty_files: u32) -> EnvironmentSnapshot {
            EnvironmentSnapshot {
                working_dir: "L:/CCSpace/Wem".into(),
                git_branch: Some("master".into()),
                git_dirty_files,
                permission_bypass: true,
                ide_context: Some("active_file=session.rs".into()),
                agents: String::new(),
            }
        }
        let mut cm = cm_with(ContextManagerConfig::default());
        assert!(matches!(
            cm.observe_environment(&env(0)),
            EnvironmentDelta::First
        ));
        assert!(matches!(
            cm.observe_environment(&env(0)),
            EnvironmentDelta::Unchanged
        ));
        assert!(
            matches!(
                cm.observe_environment(&env(3)),
                EnvironmentDelta::Changed(_)
            ),
            "普通变动应走尾部增量，不能动前缀"
        );
        cm.mark_environment_stale();
        assert!(
            matches!(cm.observe_environment(&env(3)), EnvironmentDelta::First),
            "压缩后应重建基线"
        );
    }

    /// system 里那份工具指南同样只在首次 / 压缩后重建：运行中新启用来源、
    /// 注册表新增工具都不改它（指南是缓存前缀，一抖就整段失效）。声明的
    /// 结构化部分（Provider 的 tools 参数）另算——它随最新解析结果走
    #[test]
    fn tool_guide_is_frozen_until_refreshed() {
        let mut cm = cm_with(ContextManagerConfig::default());
        let registry = ToolRegistry::new();
        crate::tests::install_optional_source(&registry, "demo", "mcp__demo__probe");
        // 名单即候选：base 是可选工具不在名单里的那份，with_optional 是名单全量
        let without_optional: Vec<String> = registry
            .all_names()
            .into_iter()
            .filter(|name| name != "mcp__demo__probe")
            .collect();
        let base = AgentToolSet::resolve(&registry, Some(&without_optional), &[], "test", "", 0);
        let with_optional =
            AgentToolSet::resolve(&registry, Some(&registry.all_names()), &[], "test", "", 0);
        assert!(with_optional.contains("mcp__demo__probe"));
        assert_eq!(cm.guide_tools(&base).defs().len(), base.defs().len());
        assert_eq!(
            cm.guide_tools(&with_optional).defs().len(),
            base.defs().len(),
            "首次冻结之后，指南不随工具面变化"
        );
        cm.refresh_guide_tools(&with_optional);
        assert_eq!(
            cm.guide_tools(&with_optional).defs().len(),
            with_optional.defs().len()
        );
    }

    /// 后台摘要的起跑门槛：没有在途、没有待应用、压不动未达上限。
    /// 判据是 summary_gate（决策读它），取走请求本身不再带闸门
    #[test]
    fn summary_gate_follows_in_flight_pending_and_stall() {
        let mut cm = cm_with(ContextManagerConfig::default());
        assert_eq!(cm.summary_gate(), decide::SummaryGate::Allowed);

        let job_id = cm.mark_compact_started();
        assert_eq!(
            cm.summary_gate(),
            decide::SummaryGate::Busy,
            "在途：不重复起"
        );
        assert_eq!(cm.compact_status(), CompactStatus::Running);

        assert!(cm.mark_compact_done(job_id, MessageFold::new("s".into(), 10, 10)));
        assert_eq!(
            cm.summary_gate(),
            decide::SummaryGate::Busy,
            "待应用：不重复起"
        );
        assert_eq!(cm.compact_status(), CompactStatus::Pending);

        // 取出即消费（状态回 Idle），闸门重新打开
        assert!(cm.take_pending_compact().is_some());
        assert_eq!(cm.summary_gate(), decide::SummaryGate::Allowed);
    }

    #[test]
    fn stale_background_result_is_rejected_after_clear() {
        let mut cm = cm_with(ContextManagerConfig::default());
        cm.calibrate(Usage {
            input_tokens: 800,
            output_tokens: 10,
            ..Default::default()
        });
        let old_job = cm.mark_compact_started();
        cm.clear_conversation();

        assert!(!cm.mark_compact_done(old_job, MessageFold::new("old".into(), 0, 0)));
        assert!(cm.take_pending_compact().is_none());
        assert_eq!(cm.compact_status(), CompactStatus::Idle);
    }

    #[test]
    fn model_switch_rejects_stale_background_result() {
        let mut cm = cm_with(ContextManagerConfig::default());
        cm.observe_model("model-a");
        let old_job = cm.mark_compact_started();

        cm.observe_model("model-b");
        assert!(!cm.mark_compact_done(old_job, MessageFold::new("old".into(), 0, 0)));
    }

    /// 热重载推同一份配置什么都不动，在途的结果照旧能落地；换了线，在途结果是按
    /// 旧线压的，作废
    #[test]
    fn reconfigure_invalidates_in_flight_work_only_when_the_config_changes() {
        let mut cm = cm_with(ContextManagerConfig::default());
        let same_line_job = cm.mark_compact_started();
        cm.reconfigure(ContextManagerConfig::default());
        assert!(
            cm.mark_compact_done(same_line_job, MessageFold::new("s".into(), 0, 0)),
            "同一份配置：在途结果照旧能落地"
        );

        let other_line_job = cm.mark_compact_started();
        cm.reconfigure(ContextManagerConfig {
            compact_threshold: 0.7,
            ..ContextManagerConfig::default()
        });
        assert!(!cm.mark_compact_done(other_line_job, MessageFold::new("old".into(), 0, 0)));
        assert_eq!(cm.config().compact_threshold, 0.7);
    }

    /// 折叠换了视图，按折叠前那份快照做的摘要就不能再落地：视图折叠后又长回原
    /// 长度时 replaced 这个下标指的是另一段消息，长度判据看不出来。判据是代际，
    /// 且被丢弃的任务照样复位在途位——否则闸门永久停在 Busy
    #[tokio::test]
    async fn a_fold_invalidates_the_summary_computed_before_it() {
        let mut cm = cm_with(ContextManagerConfig::default());
        for i in 0..6 {
            cm.append_message(AgentMessage::user(format!("m{i}")));
        }
        let job_id = cm.mark_compact_started();
        // 摘要跑的过程中视图折叠过一次（取代前 4 条 → 只剩摘要 + 尾部），
        // 之后又追加到原来的 6 条
        assert!(
            cm.apply_compact(
                MessageFold::new("summary".into(), 4, 6),
                CompactionReason::OverLine,
            )
            .await
            .unwrap()
        );
        for i in 0..3 {
            cm.append_message(AgentMessage::user(format!("n{i}")));
        }
        assert_eq!(cm.messages().len(), 6, "视图已长回快照长度");
        assert!(
            cm.message_view.accepts(6),
            "长度判据看不出中间折过一次：只有代际判得出"
        );

        assert!(
            !cm.mark_compact_done(job_id, MessageFold::new("stale".into(), 4, 6)),
            "折叠前算出来的摘要必须被丢弃"
        );
        assert!(cm.take_pending_compact().is_none(), "待应用槽里没有东西");
        assert_eq!(cm.compact_status(), CompactStatus::Idle);
        assert_eq!(
            cm.summary_gate(),
            decide::SummaryGate::Allowed,
            "在途位已复位：闸门重新打开"
        );
    }

    #[test]
    fn no_progress_counter_and_stall() {
        let mut cm = cm_with(ContextManagerConfig::default());
        cm.calibrate(Usage {
            input_tokens: 900,
            output_tokens: 10,
            ..Default::default()
        });
        // 应用后仍超压缩线：压不动计数累加，第 2 次（=max_retries）置警告标记
        cm.record_compact_effect();
        assert!(!cm.compact_stalled(), "首次未达上限，无警告");
        cm.record_compact_effect();
        assert!(cm.compact_stalled(), "达上限置位：之后每份报告都带着它");
        // 达上限后不再起任务（决策读到 Exhausted 就停手，不再「请求了再丢掉」）
        assert_eq!(cm.summary_gate(), decide::SummaryGate::Exhausted);
        // 用量降回线下：清零；用量已低，也不该再调度
        cm.calibrate(Usage {
            input_tokens: 100,
            output_tokens: 10,
            ..Default::default()
        });
        cm.reestimate(&ModelContext {
            system: String::new(),
            tool_set: AgentToolSet::empty(),
            entries: Vec::new(),
        });
        cm.record_compact_effect();
        assert_eq!(
            cm.summary_gate(),
            decide::SummaryGate::Allowed,
            "用量降回线下后应重新允许压缩"
        );
    }

    #[tokio::test]
    async fn context_preview_does_not_mutate_runtime_state() {
        let handle = test_deps().born(
            init_with(),
            shared_with(Arc::new(InMemoryRecorder::default())),
        );
        let working_dir = tempfile::tempdir().expect("系统临时目录不可用");
        let used_before = handle.state.lock().await.snapshot().used;
        // 与循环同一条解析：全量名单、默认预算
        let registry = crate::tests::probe_registry();
        let tools = Arc::new(AgentToolSet::resolve(
            &registry,
            None,
            &[],
            "test",
            "",
            DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS,
        ));

        let assembled = handle
            .assemble(
                AssembleRequest {
                    working_dir: working_dir.path().to_path_buf(),
                    step: 0,
                    model: "model-a".to_string(),
                    system_prompt_override: None,
                    tools,
                    context_budget_tokens: 1_000,
                    user_context: UserContext::default(),
                    roster_summary: String::new(),
                    permission_bypass: false,
                },
                AssemblyMode::Preview,
            )
            .await
            .unwrap();
        let report = assembled.report;
        let context = assembled
            .context
            .expect("产品的预览把组合产物一并交回：RPC 的条目正文从它来");

        assert!(!ContextProjector.project(&context).system.is_empty());
        assert_eq!(report.step, None, "预览不对应任何一步");
        assert_eq!(report.budget_tokens, 1_000);
        assert!(report.used.tools > 0);
        let after = handle.state.lock().await.snapshot();
        assert_eq!(after.used, used_before);
        assert!(after.recent_usage.is_empty(), "预览不能追加 usage 样本");
        assert!(
            handle.state.lock().await.last_environment.is_none(),
            "预览不能提交环境基线"
        );
        // 说明书缓存允许被预览填上：它只是同一份文件内容的缓存，不改变任何
        // 决策——首段与组装共用同一条路之后，预览不再自带只读的加载分支
    }

    /// 查询口的快路径：Step 组装之后 report() 给的就是那一步的报告（整份相等）；
    /// 整表替换之后缓存作废，再查是现算的一份（step 为 None、占用按新视图算）
    #[tokio::test]
    async fn report_gives_the_last_step_report_until_the_account_changes() {
        let handle = test_deps().born(
            init_with(),
            shared_with(Arc::new(InMemoryRecorder::default())),
        );
        let working_dir = tempfile::tempdir().expect("系统临时目录不可用");
        let assembled = handle
            .assemble(
                AssembleRequest {
                    working_dir: working_dir.path().to_path_buf(),
                    step: 3,
                    model: "model-a".to_string(),
                    system_prompt_override: None,
                    tools: Arc::new(AgentToolSet::empty()),
                    context_budget_tokens: 1_000,
                    user_context: UserContext::default(),
                    roster_summary: String::new(),
                    permission_bypass: false,
                },
                AssemblyMode::Step {
                    api: Arc::new(SummaryProvider { fail: false }),
                },
            )
            .await
            .unwrap();
        assert_eq!(
            handle.report().await,
            assembled.report,
            "组装之后状态没变：给的就是这一步的报告"
        );

        handle
            .replace_all(vec![AgentMessage::user("字".repeat(300))])
            .await;
        let recomputed = handle.report().await;
        assert_eq!(recomputed.step, None, "账变了：现算的一份不对应任何一步");
        assert_eq!(recomputed.budget_tokens, 1_000, "额度按管理器此刻的");
        assert!(recomputed.used.messages > 0, "占用按新视图算");
    }

    /// 换模型推进来的额度立刻进报告的分母，不等下一次组装；从没组装过的账按
    /// 消息视图现算（没有分段之外的固定项）
    #[tokio::test]
    async fn set_budget_reaches_the_report_before_the_next_assembly() {
        let handle = test_deps().born(
            init_with(),
            shared_with(Arc::new(InMemoryRecorder::default())),
        );
        assert_eq!(
            handle.report().await.budget_tokens,
            0,
            "没人说过额度：不拿默认窗口冒充"
        );

        handle.set_budget(2_000).await;

        let report = handle.report().await;
        assert_eq!(report.budget_tokens, 2_000, "换模型的额度立刻是分母");
        assert_eq!(report.step, None);
    }

    /// 带账本的上下文状态：边界经内存记录器写，测试从记录器读
    fn state_with_ledger() -> (ContextState, Arc<InMemoryRecorder>) {
        let recorder = Arc::new(InMemoryRecorder::default());
        let cm = ContextState::new(
            init_with(),
            Arc::new(crate::agent::prompt::DefaultPrompt),
            Arc::new(crate::tests::TestProbe),
            recorder.clone(),
            ContextManagerConfig::default(),
        );
        (cm, recorder)
    }

    /// 记过账的压缩边界各取代了几条
    fn replaced_counts(recorder: &InMemoryRecorder) -> Vec<usize> {
        recorder
            .boundaries()
            .into_iter()
            .filter_map(|boundary| match boundary {
                RecorderBoundary::Compact {
                    replaced_messages, ..
                } => Some(replaced_messages),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn apply_compact_keeps_messages_added_after_snapshot() {
        // 差量安全：压缩跑的期间新增的消息原样保留（来源也找回）
        let (mut cm, ledger) = state_with_ledger();
        cm.observe_budget(1000);
        for i in 0..6 {
            cm.append_message(AgentMessage::user(format!("m{i}")));
        }
        // 后台基于前 6 条做摘要（快照 6 条、取代前 4 条 → 尾部保 m4/m5），
        // 压缩期间又落了 2 条
        cm.append_message(AgentMessage::user("after-1"));
        // 差量条目用另一种种类落进来（压缩期间的内容原样保留，种类也不动）
        cm.append_message(AgentMessage::custom("probe_kind", "after-2"));

        assert!(
            cm.apply_compact(
                MessageFold::new("summary".into(), 4, 6),
                CompactionReason::OverLine,
            )
            .await
            .unwrap()
        );
        let texts: Vec<String> = cm
            .messages()
            .iter()
            .filter_map(|m| m.text_content().map(str::to_string))
            .collect();
        assert_eq!(texts, vec!["summary", "m4", "m5", "after-1", "after-2"]);
        // 摘要种类 Compact；尾条原样找回；差量条目保原种类
        assert_eq!(cm.messages()[0].kind(), &MessageKind::Compact);
        assert_eq!(cm.messages()[2].kind(), &MessageKind::Conversation);
        assert_eq!(
            cm.messages()[4].kind(),
            &MessageKind::Custom("probe_kind".into())
        );
        assert_eq!(
            replaced_counts(&ledger),
            vec![4],
            "消息记录记的是被取代的条数"
        );

        // 过期守卫：快照比当前视图长（期间发生过其他折叠）→ 消息记录与视图都不动
        assert!(
            !cm.apply_compact(
                MessageFold::new("stale".into(), 0, 999),
                CompactionReason::OverLine,
            )
            .await
            .unwrap()
        );
        assert_eq!(cm.messages().len(), 5, "过期结果不得改动消息列表");
        assert_eq!(
            cm.history().summaries,
            1,
            "过期判过才记历史：丢了的结果不算压过"
        );
        assert_eq!(
            replaced_counts(&ledger),
            vec![4],
            "过期结果不得写消息记录：判据落在写之前，才没有「消息记录已写、视图拒收」"
        );
    }

    /// 折叠一落账，「占了多少」立刻降到新视图的估算。
    /// 只清锚点不重算是错的：它会继续返回折叠前那个数，直到下一次组装。
    /// 手动 /compact 之后没人补这一步，界面上就永远不降
    #[tokio::test]
    async fn fold_resets_usage_to_the_new_view() {
        let mut cm = cm_with(ContextManagerConfig::default());
        cm.set_messages(vec![
            AgentMessage::user("字".repeat(400)),
            AgentMessage::user("字".repeat(400)),
            AgentMessage::user("字".repeat(200)),
        ]);
        assert_eq!(cm.snapshot().used, 1_000);
        // provider 报得比估算多：锚点把占用抬到窗口上限
        cm.calibrate(Usage {
            input_tokens: 1_200,
            output_tokens: 10,
            ..Default::default()
        });
        assert_eq!(cm.snapshot().used, 1_200);

        // 前两条折成一条 10 token 的摘要，保留最后一条 200
        assert!(
            cm.apply_compact(
                MessageFold::new("字".repeat(10), 2, 3),
                CompactionReason::OverLine,
            )
            .await
            .unwrap()
        );

        assert_eq!(
            cm.snapshot().used,
            210,
            "折叠后立刻按新视图重估：摘要 10 + 尾部 200，锚点作废"
        );
        assert_eq!(
            cm.history(),
            CompactionHistory {
                folded_messages: 2,
                summaries: 1,
                last: Some(CompactionReason::OverLine),
            }
        );
        assert_eq!(cm.summary_covered(), Some(2));
    }

    // ─── trait 面（后台压缩的两个循环入口）───────────────────────

    // ─── 账上的标签：读前守卫的事实从哪来 ──────────────────────

    /// 「模型看过什么」只来自有效上下文：read_file 把 file.seen 贴在结果消息上，
    /// 消息经记录器落账、进账；下一步执行门的快照从账取，write_file 查它放行，
    /// 写完贴的标签又是下一次 apply_patch 的依据。摘要顶替了那些消息，标签随之
    /// 消失，守卫回到「没读过」；fork 转交（整表放回带着标签的消息）照旧放行
    #[tokio::test]
    async fn file_seen_follows_the_effective_context() {
        use crate::agent::prompt::DefaultPrompt;
        use crate::agent::storage::SharedSnapshots;
        use crate::agent::tools::Tool;
        use crate::agent::tools::builtin::apply_patch::ApplyPatch;
        use crate::agent::tools::builtin::read_file::FileRead;
        use crate::agent::tools::builtin::write_file::FileWrite;
        use wem_agent_core::agent::runtime::ToolResultFact;

        let dir = tempfile::tempdir().expect("系统临时目录不可用");
        std::fs::write(dir.path().join("a.txt"), "l1\nl2\n").unwrap();
        let sessions_root = tempfile::tempdir().expect("系统临时目录不可用");
        let recorder = Arc::new(InMemoryRecorder::default());
        let handle = test_deps().born(init_with(), shared_with(recorder.clone()));
        let snapshots = || Arc::new(SharedSnapshots::in_memory());
        let prompt = || Arc::new(DefaultPrompt) as Arc<dyn Prompt>;
        let write = || FileWrite::for_test(snapshots(), prompt());
        let patch = || ApplyPatch::for_test(snapshots(), prompt());
        // 一步的工具结果：经记录器落成消息，再进账（与循环的 record_tool_results 同一条路）
        let commit = |result: wem_agent_core::agent::tools::ToolResult, call_id: &'static str| {
            let recorder = recorder.clone();
            let handle = handle.clone();
            async move {
                let message = recorder
                    .tool_results(&[ToolResultFact {
                        call_id: call_id.into(),
                        outcome: result,
                    }])
                    .await
                    .expect("内存记录器不会失败");
                handle.append(vec![message]).await;
            }
        };
        // 下一步执行门交给工具的快照：从账取
        let next_ctx = || async {
            let facts = handle.tagged(None, None).await;
            crate::tests::with_facts(
                crate::tests::test_ctx(dir.path(), sessions_root.path()),
                facts,
            )
        };

        // 读：结果消息带着 file.seen 进账
        let read = FileRead
            .execute(
                serde_json::json!({ "files": [{ "path": "a.txt" }] }),
                &crate::tests::test_ctx(dir.path(), sessions_root.path()),
            )
            .await;
        assert_eq!(read.tags.len(), 1, "读完成功贴一条事实");
        commit(read, "call-1").await;
        let facts = handle.tagged(Some("file.seen"), None).await;
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].seq, 0, "seq 是有效消息里的位置");

        // 写：查账放行；写完贴的整文件事实进账
        let r = write()
            .execute(
                serde_json::json!({"path": "a.txt", "content": "L1\nl2\n"}),
                &next_ctx().await,
            )
            .await;
        assert!(!r.is_error(), "读过的文件应能覆盖: {}", r.content);
        commit(r, "call-2").await;

        // 补丁：按写结果贴的 hunk 行区间放行
        let r = patch()
            .execute(
                serde_json::json!({"patch": "*** Begin Patch\n*** Update File: a.txt\n-l2\n+L2\n*** End Patch"}),
                &next_ctx().await,
            )
            .await;
        assert!(
            !r.is_error(),
            "自己刚写过的文件应能接着打补丁: {}",
            r.content
        );
        commit(r, "call-3").await;

        // fork 转交：父的有效消息整表放给子，带着标签一起；父读过全文又打过补丁，
        // 贴回的覆盖仍是整文件，子接着整文件覆盖也放行
        let child = test_deps().born(
            ContextManagerInit {
                initial_context: handle.messages().await,
                scope_cancel: CancellationToken::new(),
            },
            shared_with(Arc::new(InMemoryRecorder::default())),
        );
        let child_facts = child.tagged(None, None).await;
        assert_eq!(child_facts.len(), handle.tagged(None, None).await.len());
        let ctx = crate::tests::with_facts(
            crate::tests::test_ctx(dir.path(), sessions_root.path()),
            child_facts,
        );
        let r = write()
            .execute(
                serde_json::json!({"path": "a.txt", "content": "from child\nL2\n"}),
                &ctx,
            )
            .await;
        assert!(
            !r.is_error(),
            "fork 出的子 agent 带着父的读结果: {}",
            r.content
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "from child\nL2\n"
        );
        std::fs::write(dir.path().join("a.txt"), "L1\nL2\n").unwrap();

        // 压缩：摘要顶替全部结果消息，标签随之消失——守卫回到没读过（摘要不等于看过）
        let len = handle.messages().await.len();
        let mut state = handle.state.lock().await;
        assert!(
            state
                .apply_compact(
                    MessageFold::new("摘要".into(), len, len),
                    CompactionReason::Manual,
                )
                .await
                .unwrap()
        );
        drop(state);
        assert!(handle.tagged(None, None).await.is_empty());
        let r = write()
            .execute(
                serde_json::json!({"path": "a.txt", "content": "after compact\n"}),
                &next_ctx().await,
            )
            .await;
        assert!(r.is_error(), "压缩后要重读");
        assert!(
            r.content
                .contains(&DefaultPrompt.text(PromptText::FileNotRead)),
            "{}",
            r.content
        );
    }

    /// 摘要替身：要么给一段短摘要，要么失败
    struct SummaryProvider {
        fail: bool,
    }

    #[async_trait::async_trait]
    impl ModelApi for SummaryProvider {
        async fn stream_generation(
            &self,
            _system: &str,
            _messages: &[wem_agent_core::model::vocabulary::ModelMessage],
            _tools: &[wem_agent_core::model::ToolDef],
        ) -> Result<wem_agent_core::model::GenerationStream, wem_agent_core::model::ModelApiError>
        {
            unreachable!("压缩不走流式生成");
        }

        async fn complete_generation(
            &self,
            _system: &str,
            _messages: &[wem_agent_core::model::vocabulary::ModelMessage],
            _tools: &[wem_agent_core::model::ToolDef],
        ) -> Result<String, wem_agent_core::model::ModelApiError> {
            if self.fail {
                Err(wem_agent_core::model::ModelApiError::StreamParse(
                    "摘要失败".into(),
                ))
            } else {
                Ok("摘要".into())
            }
        }
    }

    /// 一台管理器 + 计账的记录器：落了几次 Compact 就是被调用压缩几次的证据
    async fn manager_with_ledger(
        budget: u32,
    ) -> (Arc<DefaultContextManager>, Arc<InMemoryRecorder>) {
        let compacts = Arc::new(InMemoryRecorder::default());
        let handle = test_deps().born(init_with(), shared_with(compacts.clone()));
        // 本步的额度由组装请求带来：测试不走请求，直接种进状态
        handle.state.lock().await.observe_budget(budget);
        (handle, compacts)
    }

    /// 计数的摘要替身：只数被调用几次
    struct CountingProvider(std::sync::Arc<std::sync::atomic::AtomicUsize>);

    #[async_trait::async_trait]
    impl ModelApi for CountingProvider {
        async fn stream_generation(
            &self,
            _system: &str,
            _messages: &[wem_agent_core::model::vocabulary::ModelMessage],
            _tools: &[wem_agent_core::model::ToolDef],
        ) -> Result<wem_agent_core::model::GenerationStream, wem_agent_core::model::ModelApiError>
        {
            unreachable!("压缩不走流式生成");
        }

        async fn complete_generation(
            &self,
            _system: &str,
            _messages: &[wem_agent_core::model::vocabulary::ModelMessage],
            _tools: &[wem_agent_core::model::ToolDef],
        ) -> Result<String, wem_agent_core::model::ModelApiError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok("摘要".into())
        }
    }

    /// 压缩这一路用哪个模型接口只有一处判：[agent].compaction.model 配了就用
    /// 快照里造好的那份，三档都不例外——超窗恢复原先吃的本轮接口，配置被无视
    #[tokio::test]
    async fn every_compact_mode_uses_the_configured_compaction_model() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let compaction_calls = Arc::new(AtomicUsize::new(0));
        let compaction_api: Arc<dyn ModelApi> =
            Arc::new(CountingProvider(compaction_calls.clone()));
        let catalog = crate::agent::catalog::snapshot::handle(
            crate::agent::catalog::snapshot::CatalogSnapshot {
                compaction_api: Some(compaction_api),
                ..Default::default()
            },
        );
        let handle = ContextManagerDeps {
            catalog,
            ..test_deps()
        }
        .born(
            init_with(),
            shared_with(Arc::new(InMemoryRecorder::default())),
        );
        handle.state.lock().await.observe_budget(1_000);

        let run_calls = Arc::new(AtomicUsize::new(0));
        let run_api: Arc<dyn ModelApi> = Arc::new(CountingProvider(run_calls.clone()));
        let overflowed = || -> Vec<AgentMessage> {
            (0..6)
                .map(|_| AgentMessage::user("字".repeat(200)))
                .collect()
        };

        // ① 手动（/compact）
        handle.replace_all(overflowed()).await;
        assert!(
            handle
                .compact(CompactMode::Immediate, run_api.clone())
                .await
                .unwrap(),
            "六条 200 字的正文装得下压缩范围，摘要应成功"
        );
        // ② 超窗恢复
        handle.replace_all(overflowed()).await;
        assert!(
            handle
                .compact(CompactMode::Recover, run_api.clone())
                .await
                .unwrap()
        );

        assert_eq!(
            compaction_calls.load(Ordering::SeqCst),
            2,
            "手动与超窗恢复都用配好的压缩模型"
        );
        assert_eq!(
            run_calls.load(Ordering::SeqCst),
            0,
            "本轮接口一次都不该被用"
        );
    }

    /// 没配 [agent].compaction.model：压缩沿用本轮接口（会话主模型，命中前缀缓存）
    #[tokio::test]
    async fn compacting_without_a_configured_model_uses_the_run_api() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        // 快照里的 compaction_api 默认就是 None：没配压缩模型
        let handle = test_deps().born(
            init_with(),
            shared_with(Arc::new(InMemoryRecorder::default())),
        );
        handle.state.lock().await.observe_budget(1_000);

        let run_calls = Arc::new(AtomicUsize::new(0));
        let run_api: Arc<dyn ModelApi> = Arc::new(CountingProvider(run_calls.clone()));
        let overflowed = || -> Vec<AgentMessage> {
            (0..6)
                .map(|_| AgentMessage::user("字".repeat(200)))
                .collect()
        };

        handle.replace_all(overflowed()).await;
        assert!(
            handle
                .compact(CompactMode::Immediate, run_api.clone())
                .await
                .unwrap(),
            "六条 200 字的正文装得下压缩范围，摘要应成功"
        );
        handle.replace_all(overflowed()).await;
        assert!(
            handle
                .compact(CompactMode::Recover, run_api.clone())
                .await
                .unwrap()
        );

        assert_eq!(
            run_calls.load(Ordering::SeqCst),
            2,
            "没配压缩模型：手动与超窗恢复都走本轮接口"
        );
    }

    /// 六条 20k 的正文（120k，装不进 100k 窗口）
    async fn overflowed_handle() -> (Arc<DefaultContextManager>, Arc<InMemoryRecorder>) {
        let (handle, compacts) = manager_with_ledger(100_000).await;
        handle
            .replace_all(
                (0..6)
                    .map(|_| AgentMessage::user("字".repeat(20_000)))
                    .collect(),
            )
            .await;
        (handle, compacts)
    }

    /// 超窗恢复两步：先把账填到窗口上限，再就地压缩。压缩失败时账不回滚——
    /// 下次组装的触线判据仍认这笔账，而不是盲目重发
    #[tokio::test]
    async fn overflow_recovery_fills_the_usage_then_folds_in_place() {
        let (cm, compacts) = overflowed_handle().await;
        let failing: Arc<dyn ModelApi> = Arc::new(SummaryProvider { fail: true });
        assert!(
            !cm.compact(CompactMode::Recover, failing)
                .await
                .unwrap_or(false),
            "压缩失败就放弃重发"
        );
        assert_eq!(
            cm.report().await.used.total,
            100_000,
            "账已填到窗口上限，失败也不回滚"
        );
        assert_eq!(replaced_counts(&compacts).len(), 0);

        let ok: Arc<dyn ModelApi> = Arc::new(SummaryProvider { fail: false });
        assert!(
            cm.compact(CompactMode::Recover, ok).await.unwrap_or(false),
            "压缩成功才重发"
        );
        let messages = cm.messages().await;
        assert_eq!(messages.len(), 5, "摘要 + 保留的尾部 4 条");
        assert_eq!(messages[0].kind(), &MessageKind::Compact);
    }

    /// 手动压缩期间模型调用不持锁：摘要卡着时 usage 照常立刻返回
    #[tokio::test]
    async fn manual_compaction_keeps_reads_available_while_the_summary_is_pending() {
        /// 摘要卡在闸门上：进了模型调用先报一声，再等测试放行
        struct Gated {
            entered: Arc<tokio::sync::Notify>,
            gate: Arc<tokio::sync::Notify>,
        }

        #[async_trait::async_trait]
        impl ModelApi for Gated {
            async fn stream_generation(
                &self,
                _system: &str,
                _messages: &[wem_agent_core::model::vocabulary::ModelMessage],
                _tools: &[wem_agent_core::model::ToolDef],
            ) -> Result<wem_agent_core::model::GenerationStream, wem_agent_core::model::ModelApiError>
            {
                unreachable!("压缩不走流式生成");
            }

            async fn complete_generation(
                &self,
                _system: &str,
                _messages: &[wem_agent_core::model::vocabulary::ModelMessage],
                _tools: &[wem_agent_core::model::ToolDef],
            ) -> Result<String, wem_agent_core::model::ModelApiError> {
                self.entered.notify_one();
                self.gate.notified().await;
                Ok("摘要".into())
            }
        }

        let (cm, _) = manager_with_ledger(1_000).await;
        cm.replace_all(
            (0..6)
                .map(|_| AgentMessage::user("字".repeat(200)))
                .collect(),
        )
        .await;
        let entered = Arc::new(tokio::sync::Notify::new());
        let gate = Arc::new(tokio::sync::Notify::new());
        let api: Arc<dyn ModelApi> = Arc::new(Gated {
            entered: entered.clone(),
            gate: gate.clone(),
        });
        let compaction = {
            let cm = cm.clone();
            let api = api.clone();
            tokio::spawn(
                async move { cm.compact(CompactMode::Immediate, api).await.expect("压成") },
            )
        };
        // 等摘要真的进了模型调用：之前读得到只说明还没开始
        tokio::time::timeout(std::time::Duration::from_secs(2), entered.notified())
            .await
            .expect("摘要应进入模型调用");
        assert!(!compaction.is_finished(), "闸门没放行，压缩不会结束");
        tokio::time::timeout(std::time::Duration::from_secs(2), cm.report())
            .await
            .expect("摘要期间报告仍可查");
        gate.notify_one();
        compaction.await.expect("任务不 panic");
        assert_eq!(cm.messages().await.len(), 5, "摘要 + 保留的尾部 4 条");
    }
}
