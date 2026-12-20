//! AgentProfile — 一个 agent 的出生档案：不算组件的数据。
//!
//! 组件集里是活对象，运行中可以整套换；出生档案是数——这个 agent 是谁、在哪干活、
//! 预算多少、能用哪些工具、身份段怎么覆盖、上下文从什么起步。出生时定下，运行中
//! 不改：要改就按新配置重装一个 agent（配置才是能存的那一份）

use std::path::PathBuf;

use tokio_util::sync::CancellationToken;

use crate::agent::message::AgentMessage;

use super::context_policy::{ContextPolicy, UserContext};

/// 一次出生所需的全部输入：不算组件的那一部分。字段有名字，不靠位置记
pub struct AgentProfile {
    /// 会话内唯一身份：主 agent 恒为 "main"，其余由装配方分配
    pub id: String,
    /// 会话里的关联键（None = 会话的主 agent）：路由按它寻址，日志、审计与模型输入
    /// 拿它当身份标签，也据此判断谁要交回报告
    pub agent_id: Option<String>,
    /// 工作目录（文件夹事实、AGENTS.md 查找、工具的工作根）
    pub working_dir: PathBuf,
    /// 单轮预算（input+output 累计硬上限；None = 不限）
    pub budget_tokens: Option<u64>,
    /// 上下文窗口上限：装配方按自己的配置选好档算出的那一个数。
    /// None = 跟随模型声明的窗口。内核不认识「档」，只在上限内取小
    pub context_max_tokens: Option<u32>,
    /// 出生时这个 agent 选的模型声明的窗口（装配方查目录得来）：只是出生额度的输入，
    /// 每个 Turn 开始按解析出的模型重设
    pub window: Option<u32>,
    /// 工具白名单（派发方给的收窄名单，运行期配置）
    pub allowed_tools: Vec<String>,
    /// 角色定义的客户端覆盖（None = 用默认身份段）
    pub system_prompt_override: Option<String>,
    /// 会话级上下文策略覆盖（None = 用全局默认）。策略是内核对外的唯一一面
    pub context_policy: Option<ContextPolicy>,
    /// 上下文策略的全局默认（context_policy 为空时用它）
    pub global_policy: ContextPolicy,
    /// 出生时的用户上下文：fork 从被克隆方带来，新建给默认值
    pub user_context: UserContext,
    /// 出生时的初始消息：重放产物、派发任务书或 fork 带来的上下文
    pub initial_context: Vec<AgentMessage>,
    /// 作用域级生命周期令牌：后台维护任务（后台压缩等）挂它，销毁作用域时取消；
    /// 轮级令牌从它派生
    pub scope_cancel: CancellationToken,
}
