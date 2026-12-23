//! Context — 上下文的查询形状：agent.context 返回的报告快照与报告里的几种视图
//!
//! 上下文的配置（额度 ContextLimits、上下文管理器 ContextManagerConfig）是配置形状，
//! 在 crate::settings；这里只有出线的观测结果。占用不随事件广播：内核只发
//! ContextChanged 信号，daemon 查一次报告把小数字（占用的分类、预算、压缩状态）随
//! 信号推给客户端；整份报告（分段、历史、警告）由客户端按需查 agent.context

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::wire::agent::content::ToolArtifactRefView;
use crate::wire::agent::message::{MessageKind, MessageView};

/// agent.context 的返回：某个成员此刻的上下文报告（与内核 ContextReport 一一对应），
/// 加上按条目渲染要用的组合产物。facts（有效消息上的标签）随后加
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct ContextSnapshot {
    pub session_id: String,
    pub agent_id: String,
    pub model: String,
    /// 报告对应哪一步（与 StepProgress 同一个数）；null = 预览，不对应任何一步
    #[ts(type = "number | null")]
    pub step: Option<u64>,
    /// 查这份快照时的上下文代数（与 context_changed 信号同一个计数）：比客户端
    /// 最近收到的信号旧，就是一份迟到的报告
    #[ts(type = "number")]
    pub generation: u64,
    pub entries: Vec<ContextEntryView>,
    pub stats: ContextEntryStatsView,
    pub used: ContextUsedView,
    /// 这一步的硬上限（模型窗口与角色额度取小）
    pub budget_tokens: u32,
    pub compact: CompactStatus,
    /// 最近几次 provider 上报的采样（新的在后）
    pub recent_usage: Vec<ContextUsageSampleView>,
    /// 按请求顺序的分段：system、工具声明，然后是环境项、摘要与消息
    pub segments: Vec<ContextSegmentView>,
    pub history: CompactionHistoryView,
    /// 压不动、推迟的可选来源、环境块截断这一类事实的字句
    pub warnings: Vec<String>,
}

/// 下一次模型输入中的一项，顺序与实际组装顺序一致。
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum ContextEntryView {
    System(String),
    ToolSet(ContextToolSetView),
    Runtime(ContextRuntimeView),
    Message(MessageView),
}

/// 一个 Step 冻结的完整工具声明。
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct ContextToolSetView {
    #[ts(type = "number")]
    pub generation: u64,
    pub tools: Vec<ContextToolDefinitionView>,
    pub deferred_sources: Vec<String>,
}

/// 当前机器或工作区带来的临时信息。
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct ContextRuntimeView {
    /// 首次环境基线投影进 system；后续变化作为 Runtime 项插入当前位置。
    pub initial: bool,
    pub content: String,
}

/// ModelContext 中一项工具声明。
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct ContextToolDefinitionView {
    pub name: String,
    pub description: String,
    pub input_schema: serde_json::Value,
}

/// 报告里的一段（按请求顺序）
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
#[serde(tag = "type", content = "payload", rename_all = "snake_case")]
pub enum ContextSegmentView {
    /// system 字段：来源是默认模板还是客户端覆盖
    System {
        source: SystemSourceView,
        tokens: u32,
    },
    /// 工具声明：进了声明面的来源、条数，超过 schema 预算被推迟的可选来源，
    /// 与声明总量是否越过预算（越过时可选来源一律推迟）
    Tools {
        sources: Vec<String>,
        count: usize,
        tokens: u32,
        deferred_sources: Vec<String>,
        over_budget: bool,
    },
    /// 环境项：首次基线或尾部更新
    Environment { initial: bool, tokens: u32 },
    /// 压缩摘要那条消息。覆盖的条数不知道时（重放带来的摘要）是 null
    Summary {
        tokens: u32,
        covered_messages: Option<usize>,
    },
    /// 连续的一段对话消息：start 是本请求消息序列里的起点。
    /// artifacts 是其中落盘产物的引用与引用本身的 token（已计入 tokens）
    Messages {
        start: usize,
        count: usize,
        tokens: u32,
        artifacts: Vec<(ToolArtifactRefView, u32)>,
    },
}

/// system 的来源
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum SystemSourceView {
    Default,
    Override,
}

/// 这个进程内记下的压缩历史。重启不回填：日志重放只恢复视图，计数从出生重新记
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CompactionHistoryView {
    /// 被摘要顶替的消息条数
    pub folded_messages: usize,
    /// 摘要次数（机械折叠与调模型都算）
    pub summaries: usize,
    pub last: Option<CompactionReasonView>,
}

/// 上一次压缩为什么发生
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum CompactionReasonView {
    /// 越过压缩线（后台或同步）
    OverLine,
    /// 超窗恢复：模型接口报告超长后就地压缩
    Overflow,
    /// 手动 /compact
    Manual,
}

/// 上下文占用的分类（ContextChanged 事件与 agent.context 快照携带）。total 是唯一的
/// 那个数（校准后的值）；五个分类是本地估算的分账，没校准时加起来就是 total
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ContextUsedView {
    pub total: u32,
    pub system: u32,
    /// 环境项（基线与尾部更新）
    pub environment: u32,
    /// 工具声明
    pub tools: u32,
    /// 压缩摘要那条消息
    pub summary: u32,
    /// 摘要之外的对话消息
    pub messages: u32,
}

/// 最近一次 Provider usage 与当时上下文组成的观测样本。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ContextUsageSampleView {
    #[ts(type = "number")]
    pub input_tokens: u32,
    #[ts(type = "number")]
    pub output_tokens: u32,
    #[ts(type = "number")]
    pub cached_input_tokens: u32,
    #[ts(type = "number")]
    pub cache_creation_input_tokens: u32,
    #[ts(type = "number")]
    pub context_used: u32,
    #[serde(rename = "context_budget")]
    #[ts(type = "number", rename = "context_budget")]
    pub context_budget_tokens: u32,
    #[ts(type = "number")]
    pub system_tokens: u32,
    #[ts(type = "number")]
    pub tools_tokens: u32,
    #[ts(type = "number")]
    pub runtime_tokens: u32,
    #[ts(type = "number")]
    pub messages_tokens: u32,
}

/// ContextEntryView 列表汇总。
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
pub struct ContextEntryStatsView {
    pub environment_count: usize,
    pub message_count: usize,
    pub message_by_kind: Vec<(MessageKind, usize)>,
}

/// 默认上下文预算（模型条目未声明 ctx 时的兜底）。预算属于本次模型路由：
/// 每轮组装前按「模型声明 > 此默认」解析，会话不保存固定预算。
pub const DEFAULT_MAX_CONTEXT_TOKENS: u32 = 200_000;

/// 后台压缩的状态（报告携带 → ContextChanged 事件 → 状态栏轻量标记）
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, TS)]
#[serde(rename_all = "snake_case")]
pub enum CompactStatus {
    /// 无压缩活动
    #[default]
    Idle,
    /// 后台摘要请求进行中（执行不停）
    Running,
    /// 摘要完成，等待下一个 step 边界应用
    Pending,
}

/// 前端传递的用户当前状态，注入到 system prompt
#[derive(Debug, Clone, Serialize, Deserialize, Default, TS)]
pub struct UserContextView {
    /// IDE 集成上下文（客户端采集的原始终端/编辑器状态文本，进环境层）
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ide_context: Option<String>,
}
