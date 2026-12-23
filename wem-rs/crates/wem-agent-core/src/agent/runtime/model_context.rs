//! ModelContext — 一次模型调用的完整上下文，以及组装的请求、模式与产物形状。
//!
//! 这是 ContextManager 组装出口的产物：system 与工具声明是字段，有序条目
//!（ContextEntry）在 entries。形状在内核、实现在业务（wem-agent 的
//! agent::context），循环只消费这份冻结产物与随之而来的报告（ContextReport）。

use std::sync::Arc;

use crate::agent::runtime::context_entry::ContextEntry;
use crate::agent::runtime::context_report::ContextReport;
use crate::agent::runtime::context_usage::UsageSamples;
use crate::agent::runtime::user_context::UserContext;
use crate::agent::tools::AgentToolSet;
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

/// 组装的两种模式。Step 是真要发给模型的那一步，带这一步的模型接口（组装节里的
/// 同步压缩用它；路由不上的步进不到组装）；Preview 只读地看一眼下一步，不调模型
pub enum AssemblyMode {
    Step {
        api: std::sync::Arc<dyn ModelApi>,
    },
    /// 不压缩、不动环境基线、不调模型
    Preview,
}

/// 组装的产物。报告恒有；context 是要发出去的那份——Preview 模式下可以没有
///（没有要发的东西），Step 模式下调用方按 Some 消费
pub struct Assembled {
    pub context: Option<ModelContext>,
    pub report: ContextReport,
}

/// 组装请求：一个 Step 所需的全部输入（调用方 = AgentLoop）。
/// 这个 agent 的三样输入（额度、用户上下文、名册）与这一步的事实（第几步、
/// 算好的工具表、免打扰开关）每步随请求进来，管理器不保管它们；逐 agent 的
/// 长生命周期依赖（文案、探针、记录器）与压缩配置由实现自己持有，不随请求走
#[derive(Clone)]
pub struct AssembleRequest {
    /// 对应哪一步（与 StepProgress 同一个数）：进报告，让监控把报告对上循环进度
    pub step: u64,
    /// 工作目录（文件夹事实、AGENTS.md 查找、权限引擎的工作根）
    pub working_dir: std::path::PathBuf,
    /// 本轮模型名（压缩代际按它判：模型换了，旧摘要不再属于新运行配置）
    pub model: String,
    /// 角色定义的客户端覆盖（None = 用默认身份段）
    pub system_prompt_override: Option<String>,
    /// 本步的上下文额度（模型窗口与角色额度已由调用方取最小值）
    pub context_budget_tokens: u32,
    /// 用户上下文（打开的文档 / IDE 集成；环境层的来源）
    pub user_context: UserContext,
    /// 子 agent 占用摘要（空串 = 不显示）
    pub roster_summary: String,
    /// 这一步的工具表：循环按出生名单、作用域里的来源开关与注册表此刻的状态
    /// 解析好的那一份（见 AgentToolSet::resolve），名字、声明、可见性都在里面。
    /// 管理器不认识注册表、不做集合运算——能不能用由档案、工具箱、门决定；
    /// 声明与指南都从这份快照取，冻结进产物后模型看到的和执行用的是同一份
    pub tools: Arc<AgentToolSet>,
    /// 免打扰开关的当前值（权限引擎的 bypass）：环境块按它告诉模型「ask 规则
    /// 会不会打断」。每步随请求进来——开关随时可切，装配时定死就成了假事实
    pub permission_bypass: bool,
}

/// 一次预览的产物：下一步要发的上下文与它的占用读数。
/// ContextView（业务侧的读模型）由此拼装
pub struct ContextPreview {
    pub context: ModelContext,
    pub usage: UsageSamples,
}
