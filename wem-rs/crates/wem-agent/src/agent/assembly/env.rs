//! AssemblyEnv — 装配一个 agent 时调用方必须交齐的能力。
//!
//! 这里只放 core 不认识、也不该认识的东西：工具箱、执行资源、权限引擎、
//! 记录与事件出口、文案、环境探针、配置快照、钩子句柄、产物存储。会话与
//! 数据库不在其中：产品用它们造出这里的每一项，独立使用由 defaults 配默认值。

use std::sync::{Arc, RwLock};

use tokio::sync::Mutex;

use wem_agent_core::agent::events::event_stream::AgentEventStream;
use wem_agent_core::agent::hook::SharedHooks;
use wem_agent_core::agent::permission::PermissionEngine;
use wem_agent_core::agent::runtime::resources::ExecutionResources;
use wem_agent_core::agent::runtime::{ContextPolicy, ModelSelector, RunRecorder, StatsSink};
use wem_agent_core::agent::tools::{ArtifactStore, ToolRegistry};

use crate::agent::context::EnvironmentProbe;
use crate::agent::sessions::prompt_text::DefaultPrompt;
use crate::agent::sessions::runtime_config::ConfigSnapshot;

/// 装配环境：起一个 agent 要交齐的全部外部能力，不认识会话与数据库
pub struct AssemblyEnv {
    /// 进程级工具箱：内置与 MCP 来源都注册在这里
    ///（产品：daemon 装配后交 SessionRegistry；独立使用：register_builtin_tools）
    pub tools: Arc<ToolRegistry>,
    /// 执行资源：后台作业与产品能力包
    ///（产品：SessionDeps::session_execution；独立使用：ExecutionResources::without_capabilities）
    pub execution: Arc<ExecutionResources>,
    /// 权限引擎：同一会话的主 agent 与子 agent 共享一份
    ///（产品：engine_for 读盘；独立使用：空规则集）
    pub permission: Arc<Mutex<PermissionEngine>>,
    /// 记录出口：循环交事实、上下文管理器交边界，它落盘并交回进上下文的消息
    ///（产品：SessionRecorder；独立使用：InMemoryRecorder 或 JsonlRecorder）
    pub recorder: Arc<dyn RunRecorder>,
    /// 事件出口：AgentEventStream 自己实现 EventSink，订阅者从它读过程事件
    pub sink: Arc<AgentEventStream>,
    /// 运行统计的记账口（产品与独立使用都是 AgentStats）
    pub stats: Arc<dyn StatsSink>,
    /// 模型可见文案：循环自己那 8 句与装配上下文的那 21 句都从这里取
    pub prompt: Arc<DefaultPrompt>,
    /// 环境探针：仓库根、git 状态、说明书文件名（产品：GitProbe）
    pub probe: Arc<dyn EnvironmentProbe>,
    /// 全局配置的快照句柄：窗口额度、全局策略在装配时读一次定格；压缩模型接口
    /// 由上下文管理器每次触发时读，热重载即生效
    pub settings: ConfigSnapshot,
    /// 钩子的共享句柄：agent 用时读当前那一份，热重载时换内容
    pub hooks: SharedHooks,
    /// 工具产物的存储（产品：SessionArtifactStore）
    pub artifacts: Arc<dyn ArtifactStore>,
    /// 模型路由：每轮回头问「这一轮用哪个模型」。
    /// None = 按配置里的模型名在目录里解析（独立使用的默认）
    pub selector: Option<Arc<dyn ModelSelector>>,
    /// 上下文策略的全局默认（AgentConfig.context_policy 为空时用它）
    pub global_policy: ContextPolicy,
    /// 已启用的可选工具来源：会话级、与工具面共享同一份
    pub enabled_sources: Arc<RwLock<Vec<String>>>,
}
