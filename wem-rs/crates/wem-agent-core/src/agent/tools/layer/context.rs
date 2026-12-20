//! 工具执行的上下文，每次调用由执行链构造传入。
//!
//! 字段按概念分组，不平铺：身份、环境、资源、出口。加新字段先进组，没有组再
//! 立组——不给它长回百宝箱的机会。

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use crate::agent::events::AgentUpdate;
use crate::agent::permission::Clearance;
use crate::agent::tools::question::{Question, QuestionReply};

use tokio_util::sync::CancellationToken;

use super::{artifact::ArtifactStore, spec::SourceView};

pub struct ToolIdent {
    /// 本次工具调用的 id（emit 挂工具卡片用）
    pub call_id: String,
    /// 业务作用域的关联键：内核不解释，只透传（hook payload、事件、日志）；
    /// 业务填的是会话 id，工具拿它做归属
    pub scope_id: String,
    /// 执行者的 agent id（主 agent 恒为 "main"；工具据此判断调用方是谁）
    pub agent_id: String,
}

pub struct ToolEnv {
    pub working_dir: PathBuf,
    /// 轮级令牌（用户中断 / 主 agent 让出时取消——只停当前这轮的工具调用）
    pub cancel: CancellationToken,
    /// 作用域级令牌（业务销毁整个作用域时取消——长任务随之终止，轮级中断不带走它们）
    pub scope_cancel: CancellationToken,
    /// 上下文窗口余量（给要说很多话的工具参考省着说）
    pub context_used: u32,
    pub context_max: u32,
}

/// 提问出口（ask_user 专用）：把问题推给客户端并等待回执。
/// 实现由 runtime 层注入（与审批共用挂起/等待/超时的同一套运行时机制）。
/// 返回的是回执（每问答案 + 结束原因），不是裸答案：用户作答、超时自动继续、
/// 用户放弃三者必须可分辨——只回答案时「按推荐项继续」会被模型当成用户选的。
/// auto_resolution_ms = 非阻塞问题的自动解决窗口（客户端到点按推荐项/最佳判断处理）
#[async_trait::async_trait]
pub trait AskSink: Send + Sync {
    async fn ask(&self, questions: Vec<Question>, auto_resolution_ms: Option<u64>)
    -> QuestionReply;
}

/// 事件出口：收下内核的一条更新。循环把它当唯一的事件通道，
/// ToolContext.progress 让工具回报执行进度，走的是同一个口——
/// 工具层定义，实现在 agent::events 的 AgentEventStream
#[async_trait::async_trait]
pub trait EventSink: Send + Sync {
    /// 每产生一条更新调一次。这里只把更新送出去，不承担消息记录：
    /// 记录经 RunRecorder，先落盘后进窗口的约束在那边
    async fn emit(&self, update: AgentUpdate);
}

/// 目录的只读来源。工具执行面只需要查询 SourceView，不需要完整 ToolRegistry。
pub trait SourceViewSource: Send + Sync {
    fn source_views(&self) -> Vec<SourceView>;
}

pub struct ToolResources {
    /// 目录与状态来源（source_list / source_get 使用）
    pub sources: Arc<dyn SourceViewSource>,
    /// 当前角色与工具白名单可发现的来源 id（目录查询不能泄露被策略隐藏的来源）。
    pub visible_sources: Arc<HashSet<String>>,
    /// 本 Step 实际进入工具声明面的来源 id。
    pub active_sources: Arc<HashSet<String>>,
    /// 已启用但因 Tool schema 预算延迟暴露的来源 id。
    pub deferred_sources: Arc<HashSet<String>>,

    pub ask: Arc<dyn AskSink>,
}

pub struct ToolContext {
    pub ident: ToolIdent,
    pub env: ToolEnv,
    /// 给模型看的措辞（未读先读、违规提示这些）：内核只决定「什么时候说什么」，
    /// 具体怎么说归产品，工具产出的拒绝文案从它取
    pub prompt: Arc<dyn crate::agent::prompt_text::PromptText>,
    pub resources: ToolResources,
    /// 产品的能力包（任务登记、后台执行……）：平台不解释，工具自己取回。
    /// 与 RuntimeDeps.execution.capabilities 是同一份 Arc
    pub capabilities: Arc<dyn std::any::Any + Send + Sync>,
    /// 工具产物的存储出口（结果太大时的全文、二进制产出）：与
    /// RuntimeDeps.artifact_store 是同一份 Arc。存哪由业务决定，内核只产出事实
    pub artifacts: Arc<dyn ArtifactStore>,
    /// 工具回报执行进度用
    pub progress: Arc<dyn EventSink>,
    /// 权限门签发的放行凭据。工具本体不读它——它在类型上让「执行」依赖
    /// 「放行」：构造上下文就要交凭据，而凭据只能由权限引擎签发
    pub clearance: Clearance,
}
