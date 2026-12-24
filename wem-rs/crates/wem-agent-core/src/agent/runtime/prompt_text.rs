//! 模型可见文案的出口：一个 trait、一个枚举、一个方法。
//!
//! 文案是可配置 harness 的一部分，不是内核里的字符串——措辞住在业务侧
//!（wem-agent 的 DefaultPrompt），内核只管在正确的时机带着正确的事实问。
//! 不给默认实现：一给默认值，那段文案就变成事实上的产品文案，又漏回内核。
//!
//! 一句一个变体：加一句只加一个变体，实现那边 match 不穷尽就编译不过。
//! 变体按谁定时机分三组：内核时机（循环、工具闸门、上下文规则自己说的）、
//! 装配（拼上下文时说的）、通知与拒绝（工具结果与会话通知）。
//! 参数一律借用；几个事实类型住在同一个文件——它们在内核里只有变体这一个读者。

use std::path::Path;

use crate::model::vocabulary::Role;

pub trait Prompt: Send + Sync {
    /// 每一句的唯一出口：调用方给事实，实现给措辞
    fn text(&self, text: PromptText<'_>) -> String;
}

/// 模型可见的每一句话：变体是时机，字段是这一句要说的事实
pub enum PromptText<'a> {
    // ─── 内核时机 ────────────────────────────────────────────────────
    /// 一批工具调用结构坏掉、整批丢弃时给模型的说明（errors = 各条错误）
    ToolCallsIncomplete {
        errors: &'a str,
    },
    /// 取消导致没执行的调用补的结果
    CancelledToolResult,
    /// stop hook 拒绝收尾时注入的理由
    StopHookBlock {
        reason: &'a str,
    },
    /// 单次 Run 的 token 预算用完之后给模型的收尾说明（cap = 预算上限）。
    /// 措辞里怎么指路（改哪个配置项、还是换会话）是产品的事
    BudgetExceeded {
        cap: u64,
    },
    /// 本轮可用工具有增减时给模型的通知（added / removed = 新增与移除的工具名）：
    /// 模型不会凭记忆去调已经没了的工具
    ToolsChanged {
        added: &'a [String],
        removed: &'a [String],
    },
    /// 模型调了一个不在本步工具集里的工具时回给它的说明（name = 模型写的名字，
    /// available = 本步可用的工具名）。内核不认识任何具体工具名，纠错建议与可用
    /// 清单的措辞都由业务给
    UnknownTool {
        name: &'a str,
        available: &'a [String],
    },
    /// 重复工具结果的占位（指向上文那条原文）
    RepeatResultStub,
    /// 找不到对应调用的工具结果的占位
    LostResultPlaceholder {
        tool_use_id: &'a str,
    },

    // ─── 装配 ────────────────────────────────────────────────────────
    /// 主 agent 身份段（角色定义 + 工作目录）
    MainIdentity {
        working_dir: &'a Path,
    },
    /// 子 agent 身份段：被派出去执行任务的 agent，产出汇报给派发方（parent）
    SubAgentIdentity {
        parent: &'a str,
        task_summary: &'a str,
    },
    /// 复制子 agent 的身份段（origin = 被复制的那一个）
    CopyIdentity {
        origin: &'a str,
        task_summary: &'a str,
    },
    Rules,
    /// 身份被覆写时仍追加的行为底线：override 换的是角色，底线不随角色走
    OverrideRules,
    /// 安全段（与角色定义分离：override 也不该失去安全底线）
    Safety,
    /// 工具指南段：本 Step 可用工具的使用说明（guides = 工具名 + 用法）
    ToolsSection {
        guides: &'a [(&'a str, &'a str)],
    },
    /// 文件夹说明书整段（AGENTS.md 系列；truncated = 总量超限被截断）
    FolderDoc {
        entries: &'a [(&'a Path, &'a str)],
        truncated: bool,
    },
    /// 环境块的初始段（首次组装进 system 静态尾部）
    EnvironmentBlock {
        snapshot: &'a EnvironmentSnapshot,
    },
    /// 环境变化的注入段（进消息流）
    EnvironmentUpdate {
        snapshot: &'a EnvironmentSnapshot,
    },
    /// 非 vision 模型的图片降级文案：模型收到的文字占位
    NoVisionSupport,
    /// 每请求图片总量闸：超出的旧图在组装副本里换成文字占位
    ImageOmittedTooMany,
    /// 压缩多次仍接近窗口上限的警告
    CompactStalled,
    /// 可选来源的工具声明超过 schema 预算、本步被推迟的说明（进上下文报告的警告）
    SourcesDeferred {
        sources: &'a [String],
    },
    /// 上下文装不下上限、这一步又压不下来的说明：已用多少、上限多少、为什么、
    /// 该怎么办。这一步不发送请求，用户看到的就是这一段
    ContextOverflow {
        overflow: &'a ContextOverflow,
    },
    /// 机械折叠的摘要：丢了什么、留了什么（正文按来源标注）
    FoldDigest {
        digest: &'a FoldDigest,
    },
    /// 摘要指令（接在真实请求前缀后面的唯一新输入）
    SummaryRequest,
    /// 摘要指令之后附带的一句：这段历史里最近读过的文件（空清单时不叫）。
    /// 摘要不等于看过：这一句只是让下一手知道工作碰过哪些路径
    SummaryRecentFiles {
        files: &'a [String],
    },
    /// 摘要产物写回历史时的包装
    EarlierSummary {
        summary: &'a str,
    },
    /// 子 agent 主动给主 agent 发消息的工具名（模型看得见的措辞）
    ReportChannelName,

    // ─── 通知与拒绝 ──────────────────────────────────────────────────
    /// 编辑类工具的前置拒绝：这个文件本 agent 还没读过
    FileNotRead,
    /// 编辑类工具的前置拒绝：读之后文件变了（有效上下文里那一版的版本号对不上）
    FileModifiedSinceRead,
    /// 编辑类工具的前置拒绝：要改的行区间没读过（只读过文件的一部分），ranges
    /// 是 1-based 含端点的行区间，措辞要指明该补读哪一段
    FileRangeUnseen {
        ranges: &'a [(usize, usize)],
    },
    /// 子 agent 状态变化的通知正文：只说状态与事实，用哪个工具是工具提示词的事
    SubAgentState {
        state: SubAgentState,
    },
    /// daemon 退休时对在跑任务的交代（空清单由调用方判：没有在跑的就不必交代）
    TaskInterruption {
        running: &'a [TaskLine<'a>],
    },
    /// 后台作业进度通知：只报已运行时长与新增输出尾部
    TaskProgress {
        elapsed: &'a str,
        tail: &'a str,
    },
    /// 后台作业久无动静的静默保底提醒
    TaskAttention {
        elapsed: &'a str,
        tail: &'a str,
    },
    /// 后台作业超过时限被框架停下
    TaskTimedOut {
        summary: &'a str,
    },
}

// ─── 事实类型 ──────────────────────────────────────────────────────

/// 环境快照（一次组装时刻的环境状态；变化检测的对比单元）。
/// 采集动作（找仓库根、跑 git、IDE 上下文从哪来）是实现的事，这里只有
/// 文案要渲染的事实
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct EnvironmentSnapshot {
    pub working_dir: String,
    /// git 分支（None = 非 git 目录）
    pub git_branch: Option<String>,
    /// git 未提交变更数
    pub git_dirty_files: u32,
    /// 免打扰开关（权限引擎的 bypass）：ask 规则不再询问，deny 与 Forbid 仍生效。
    /// 调用方每步从权限引擎快照读；它是会话的事实，切换后随环境变化注入
    pub permission_bypass: bool,
    /// IDE 集成上下文（客户端经 update_context 传入）
    pub ide_context: Option<String>,
    /// 子 agent 占用摘要（如 3/10（2 hibernated、1 idle 12m））
    pub agents: String,
}

/// 机械折叠的数据面：丢了什么、留了哪些正文（业务算数，措辞归实现）
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FoldDigest {
    pub dropped_results: usize,
    pub dropped_bytes: usize,
    pub dropped_errors: usize,
    pub dropped_reasoning: usize,
    /// 保留下来的对话正文：(角色, 正文)。角色就是模型协议那一侧的身份
    pub kept: Vec<(Role, String)>,
}

/// 退休交代里的一条在跑任务
pub struct TaskLine<'a> {
    pub summary: &'a str,
    pub id: &'a str,
}

/// 子 agent 的一次状态变化（发给主 agent）。事实枚举，措辞在 PromptText::SubAgentState
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubAgentState {
    /// 这一轮跑完，回待机
    Standby,
    /// 这一轮失败
    Failed,
    /// 当前这一轮被主 agent 打断
    Interrupted,
    /// 被主 agent 释放，不再是本会话的成员
    Released,
}

/// 装不下上限的上下文：已用 / 上限 + 为什么压不下来（数由判定方算，措辞归实现）
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextOverflow {
    pub used_tokens: u32,
    pub budget_tokens: u32,
    pub cause: OverflowCause,
}

/// 压不进上限的原因：四种情形各说各的，用户才知道下一步该动什么
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverflowCause {
    /// 这一步的摘要没做成：调用失败、超时，或落地前视图变了（带原因）
    SummaryFailed { error: String },
    /// 自动压缩已经停了：连续压缩没有收益，不再为它花钱
    AutoCompactionStalled,
    /// 没有可压的范围：整段历史都在保留的热区里，或只剩一条可压
    NothingToCompress,
    /// 压过之后仍超上限：固定的 system、工具声明与热区那一段本身占满了窗口
    StillOverBudget,
}
