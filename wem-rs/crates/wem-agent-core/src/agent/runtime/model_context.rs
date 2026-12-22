//! ModelContext — 一次模型调用的完整上下文，以及组装 / 预览的请求形状。
//!
//! 这是 ContextManager 组装出口的产物：system 与工具声明是字段，有序条目
//!（ContextEntry）在 entries。形状在内核、实现在业务（wem-agent 的
//! agent::context），循环只消费这份冻结产物。

use std::sync::Arc;

use crate::agent::runtime::context_entry::ContextEntry;
use crate::agent::runtime::context_policy::{ContextPolicy, UserContext};
use crate::agent::runtime::context_usage::UsageSamples;
use crate::agent::tools::{AgentToolSet, ToolRegistry};
use crate::model::ModelApi;

/// 一次模型调用的完整上下文。system 与工具声明是字段：恒在、结构上必然唯一，
/// 位置不是条目的序列问题（以前靠 validate 逐条查「第一个是不是 System、第二个
/// 是不是 ToolSet」，那是把类型能保证的事写成了运行期校验）。有序环境项与消息
/// 在构造后不再变化；占用（含本地估算）不挂在这里——它只有一个出口
///（ContextUsage::used），产物本身不携带第二个数字供人比较。
#[derive(Clone)]
pub struct ModelContext {
    pub system: String,
    pub tool_set: AgentToolSet,
    pub entries: Vec<ContextEntry>,
}

/// 组装请求：一个 Step 所需的全部输入（调用方 = AgentLoop）。
/// 这个 agent 的四样输入（生效策略、额度、用户上下文、名册）每步随请求进来，
/// 管理器不保管它们；逐 agent 的长生命周期依赖（文案、探针、记录器、压缩策略）
/// 由实现自己持有，不随请求走
pub struct AssembleRequest {
    /// 工作目录（文件夹事实、AGENTS.md 查找、权限引擎的工作根）
    pub working_dir: std::path::PathBuf,
    /// 本轮模型名（只用于身份观察，路由本身走 ModelSelector）
    pub model: String,
    /// 本步属于哪个 agent（空串 = 主 agent；未注册工具名的告警用它定位）
    pub agent_id: String,
    /// 角色定义的客户端覆盖（None = 用默认身份段）
    pub system_prompt_override: Option<String>,
    /// 本步生效的上下文策略（会话覆盖或全局默认，调用方已算好）
    pub context_policy: ContextPolicy,
    /// 本步的上下文额度（模型窗口与角色额度已由调用方取最小值）
    pub context_budget_tokens: u32,
    /// 用户上下文（打开的文档 / IDE 集成；环境层的来源）
    pub user_context: UserContext,
    /// 子 agent 占用摘要（空串 = 不显示）
    pub roster_summary: String,
    /// 进程级工具箱，本 Step 从这里解析出 AgentToolSet
    pub tools: Arc<ToolRegistry>,
    /// 本 Step 的工具名单（业务装配的产物，见 ToolSurface）
    pub tool_names: Vec<String>,
    /// 本步的模型接口（组装节里的同步压缩用它）。必填：路由不上的步进不到组装
    pub api: Arc<dyn ModelApi>,
    /// 免打扰开关的当前值（权限引擎的 bypass）：环境块按它告诉模型「ask 规则
    /// 会不会打断」。每步随请求进来——开关随时可切，装配时定死就成了假事实
    pub permission_bypass: bool,
}

/// 只读预览下一次 Step 的组装输入。与 AssembleRequest 相同的前置输入，
/// 但不执行压缩、不修改环境基线、不调用模型。
pub struct PreviewRequest {
    pub working_dir: std::path::PathBuf,
    pub agent_id: String,
    pub system_prompt_override: Option<String>,
    pub context_policy: ContextPolicy,
    pub tools: Arc<ToolRegistry>,
    pub tool_names: Vec<String>,
    pub context_budget_tokens: u32,
    pub user_context: UserContext,
    pub roster_summary: String,
    /// 与 AssembleRequest 同义：预览等于下一步真发的那份
    pub permission_bypass: bool,
}

/// 一次预览的产物：下一步要发的上下文与它的占用读数。
/// ContextView（业务侧的读模型）由此拼装
pub struct ContextPreview {
    pub context: ModelContext,
    pub usage: UsageSamples,
}
