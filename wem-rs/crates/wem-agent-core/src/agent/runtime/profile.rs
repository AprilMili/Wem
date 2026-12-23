//! AgentProfile — 一个 agent 的出生事实：不算组件的那部分。
//!
//! 组件集里是活对象，运行中可以整套换；出生档案是出生事实——这个 agent 是谁、在哪干活、
//! 归哪个作用域、预算多少、能用哪些工具（允许与拒绝两份名单）、身份段怎么覆盖、上下文
//! 从什么起步、工具声明给多少预算。其中只有
//! 作用域的取消令牌是活句柄，其余都是能存的数。出生时定下，运行中不改：要改就按
//! 新配置重装一个 agent

use std::path::PathBuf;

use tokio_util::sync::CancellationToken;

use crate::agent::message::AgentMessage;

use super::user_context::UserContext;

/// 独立使用的 agent 没有会话：作用域键固定叫这个。产品的 agent 一律给会话 id
pub const STANDALONE_SCOPE_ID: &str = "standalone";

/// Tool schema 的软预算的缺省。数字依据：内置 15 个工具整套声明实测估 2_741 token，
/// 16_384 是给它之外留出约五倍于内置量的可选来源空间。配置文件的缺省
///（wem-protocol 的 settings）与它是同一个数
pub const DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS: u32 = 16_384;

/// 一次出生所需的全部输入：不算组件的那一部分。字段有名字，不靠位置记
pub struct AgentProfile {
    /// 会话内唯一身份（装配方分配；日志、审计与工具上下文按它认人）
    pub id: String,
    /// 会话里的关联键（None = 会话的主 agent）：路由按它寻址，日志、审计与模型输入
    /// 拿它当身份标签
    pub agent_id: Option<String>,
    /// 这一轮归哪个作用域——收尾按它归属。产品给会话 id，独立使用给
    /// STANDALONE_SCOPE_ID；内核不解释它，只带进工具上下文、钩子载荷与收尾接力
    pub scope_id: String,
    /// 工作目录（文件夹事实、AGENTS.md 查找、工具的工作根）
    pub working_dir: PathBuf,
    /// 单轮预算（input+output 累计硬上限；None = 不限）
    pub budget_tokens: Option<u64>,
    /// 上下文窗口上限：装配方按自己的配置选好档算出的那一个数。
    /// None = 跟随模型声明的窗口。内核不认识「档」，只在上限内取小
    pub context_max_tokens: Option<u32>,
    /// 允许名单：None = 全部（主 agent），Some = 只给这些（子 agent 由产品按派发参数算好）。
    ///
    /// 哪些工具给哪个 agent 是装配方的事实——出生时在这里交出名单，内核不按角色猜，
    /// 也不认识任何具体工具名；每个 step 边界按它和注册表当时的来源状态拉一份工具集，
    /// 所以新注册的工具下一步自动出现，撤回的工具下一步以明确错误失败
    pub allowed_tools: Option<Vec<String>>,
    /// 拒绝名单：允许名单之内的也拿不到。主 agent 用它排除回传通道 send_to_main
    pub denied_tools: Vec<String>,
    /// 角色定义的客户端覆盖（None = 用默认身份段）
    pub system_prompt_override: Option<String>,
    /// Tool schema 的软预算：每步解析工具表时，可选来源进不进声明面按它（0 = 不限）。
    /// 与名单一样是出生事实，运行中不改——改了就按新配置重装一个 agent
    pub tool_schema_budget_tokens: u32,
    /// 出生时的用户上下文：fork 从被克隆方带来，新建给默认值
    pub user_context: UserContext,
    /// 出生时的初始消息：重放产物、派发任务书或 fork 带来的上下文
    pub initial_context: Vec<AgentMessage>,
    /// 作用域级生命周期令牌：后台维护任务（后台压缩等）挂它，销毁作用域时取消；
    /// 轮级令牌从它派生
    pub scope_cancel: CancellationToken,
}
