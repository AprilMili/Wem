//! 装配上下文时业务说的话：身份段、规则、环境块、摘要包装、编辑守卫措辞。
//!
//! 这些不是循环私话（循环的那几句在内核 LoopPrompt）——它们随上下文装配走。
//! AssemblyPrompt 以 LoopPrompt 为超 trait：一个实现同时提供两种视图，
//! `Arc<dyn AssemblyPrompt>` 可以直接当成 `Arc<dyn LoopPrompt>` 交给内核

use std::path::Path;

use wem_agent_core::agent::loop_prompt::LoopPrompt;
use wem_agent_core::agent::message::MessageKind;

pub trait AssemblyPrompt: LoopPrompt {
    /// 主 agent 身份段（角色定义 + 工作目录）
    fn main_identity(&self, working_dir: &Path) -> String;
    /// 复制子 agent 的身份段
    fn copy_identity(&self, origin: &str, task_summary: &str) -> String;
    fn rules(&self) -> String;
    /// 身份被覆写时仍追加的行为底线：override 换的是角色，底线不随角色走
    fn override_rules(&self) -> String;
    /// 安全段（与角色定义分离：override 也不该失去安全底线）
    fn safety(&self) -> String;
    /// 工具指南段：本 Step 可用工具的使用说明（guides = 工具名 + 用法）
    fn tools_section(&self, guides: &[(&str, &str)]) -> String;
    /// 文件夹说明书整段（AGENTS.md 系列；truncated = 总量超限被截断）
    fn folder_doc(&self, entries: &[(&Path, &str)], truncated: bool) -> String;
    /// 环境块的初始段（首次组装进 system 静态尾部）
    fn environment_block(&self, snapshot: &EnvironmentSnapshot) -> String;
    /// 环境变化的注入段（进消息流）
    fn environment_update(&self, snapshot: &EnvironmentSnapshot) -> String;
    /// 压缩多次仍接近窗口上限的警告
    fn compact_stalled(&self) -> String;
    /// 上下文装不下上限、这一步又压不下来的说明：已用多少、上限多少、为什么、
    /// 该怎么办。这一步不发送请求，用户看到的就是这一段
    fn context_overflow(&self, overflow: &ContextOverflow) -> String;
    /// 编辑类工具的前置拒绝：这个文件本 agent 还没读过
    fn file_not_read(&self) -> String;
    /// 编辑类工具的前置拒绝：读之后文件变了（大小与上次记录不同）
    fn file_modified_since_read(&self, recorded: u64, current: u64) -> String;
    /// 机械折叠的摘要：丢了什么、留了什么（正文按来源标注）
    fn fold_digest(&self, digest: &FoldDigest) -> String;
    /// 重复工具结果的占位（指向上文那条原文）
    fn repeat_result_stub(&self) -> String;
    /// daemon 退休时对在跑任务的交代（None = 没有在跑的任务）
    fn task_interruption(&self, running: &[TaskLine<'_>]) -> Option<String>;
    /// 后台作业进度通知：只报已运行时长与新增输出尾部
    fn task_progress(&self, elapsed: &str, tail: &str) -> String;
    /// 后台作业久无动静的静默保底提醒
    fn task_attention(&self, elapsed: &str, tail: &str) -> String;
    /// 后台作业超过时限被框架停下
    fn task_timed_out(&self, summary: &str) -> String;
    /// 子 agent 状态变化的通知正文：只说状态与事实，用哪个工具是工具提示词的事
    fn sub_agent_state(&self, state: SubAgentState) -> String;
    /// 非 vision 模型的图片降级文案：模型收到的文字占位
    fn no_vision_support(&self) -> String;
    /// 子 agent 主动给主 agent 发消息的工具名（模型看得见的措辞）
    fn report_channel_name(&self) -> &str;
    /// 摘要指令（接在真实请求前缀后面的唯一新输入）
    fn summary_request(&self) -> String;
    /// 摘要产物写回历史时的包装
    fn earlier_summary(&self, summary: &str) -> String;
    /// 找不到对应调用的工具结果的占位
    fn lost_result_placeholder(&self, tool_use_id: &str) -> String;
}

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
    /// 保留下来的对话正文：(来源种类, 正文)
    pub kept: Vec<(MessageKind, String)>,
}

/// 退休交代里的一条在跑任务
pub struct TaskLine<'a> {
    pub summary: &'a str,
    pub id: &'a str,
}

/// 子 agent 的一次状态变化（发给主 agent）。事实枚举，措辞在 AssemblyPrompt::sub_agent_state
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
