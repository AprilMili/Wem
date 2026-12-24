//! ComponentSet — 一个 agent 的组件集：core 向外面要的全部东西。
//! 七个字段是协议的实现（core 问、业务答）；四个是 core 自己的机器（工具箱、权限引擎、
//! 执行资源、事件流），业务只提供实例——比如让主 agent 与子 agent 共享同一个权限引擎。
//!
//! 快照只冻协议的实现与机器的句柄，不冻它们背后的活状态：工具箱内部可变（MCP 连上、
//! 来源开关），权限引擎的规则可热替换，钩子句柄里的引擎可换内容——这些都不必换组件集。
//!
//! 装配的方法由 core 提供（只有它认识自己的骨架与协议），组件由应用层按协议写出来
//!（wem-agent 的 catalog / context / prompt / storage / tools 与产品的 sessions）。
//! 三样必给——模型路由、上下文管理器工厂、文案——是内核按边界给不了默认值的；
//! 其余字段先填内核的空实现，装配方按需换。空实现只有一个用途：让骨架自己能
//! 实例化、能测，它们不是产品实现。
//!
//! 组件集不是数据：里面是活对象（记录器、事件流、协议实现），存不下来也不该存。
//! 能存的是配置，重启与休眠唤醒都是「从配置重建组件集，再装」。

use std::sync::{Arc, RwLock};

use tokio::sync::Mutex;

use crate::agent::events::event_stream::AgentEventStream;
use crate::agent::hook::{HookEngine, SharedHooks};
use crate::agent::permission::{PermissionEngine, RuleSet};
use crate::agent::tools::{ArtifactStore, MemoryArtifactStore, ToolRegistry};

use super::context_budget::effective_context_budget_tokens;
use super::context_manager::ContextManagerFactory;
use super::model_selector::ModelSelector;
use super::profile::STANDALONE_SCOPE_ID;
use super::prompt_text::Prompt;
use super::recorder::{InMemoryRecorder, RunRecorder};
use super::resources::ExecutionResources;
use super::stats_sink::{MemoryStats, StatsSink};

/// 一个 agent 的组件集：十一个字段，七个协议的实现加四个 core 机器的实例。
/// 字段全部公开：装配方按协议造好组件填进来，运行中经 Agent::replace_components_with 整套换
#[derive(Clone)]
pub struct ComponentSet {
    /// 模型路由：每个 Turn 开头问一次「这一轮用哪个模型」
    pub model: Arc<dyn ModelSelector>,
    /// 上下文管理器的出生工厂：出生与换组件集都经它造新的，内核不认识实现类型
    pub context: Arc<dyn ContextManagerFactory>,
    /// 模型可见文案的出口——内核里唯一的家：换文案只改这一处，一个 agent 只有一套文案。
    pub prompt: Arc<dyn Prompt>,
    /// 记录出口：循环只交事实（模型输出 / 工具结果 / 取走的排队输入 / 终态 / 通知），
    /// 业务落记录并交回要进上下文的消息
    pub recorder: Arc<dyn RunRecorder>,
    /// 运行统计的记账口
    pub stats: Arc<dyn StatsSink>,
    /// 会话级共享的活服务：产品管内容（内置工具、MCP、来源启停），不参与 Turn 快照；
    /// 内核每个 step 边界按出生名单与来源状态拉一份 AgentToolSet——本步的声明与执行
    /// 同一份，撤回或换名的工具在本步以明确错误失败（声明即契约）
    pub tools: Arc<ToolRegistry>,
    /// 工具产物的存储出口（落盘不在内核：存哪、存不存由业务实现决定）
    pub artifacts: Arc<dyn ArtifactStore>,
    /// 钩子集合（Stop / PostToolUse 这些闸门）的共享句柄：用时读当前那一份，
    /// 业务热重载时换内容——改 /hooks 不必重开会话
    pub hooks: SharedHooks,
    /// 权限引擎：会话内主 agent 与 子 agent 共享同一份，审批沉淀落在同一处
    pub permission: Arc<Mutex<PermissionEngine>>,
    /// 执行资源：后台作业登记与产品能力包
    pub execution: Arc<ExecutionResources>,
    /// 事件出口：这个 agent 的事件流（主 agent 用会话的，子 agent 用自己新建的）。
    /// 也是工具执行上下文的进度出口（ToolContext.progress）
    pub sink: Arc<AgentEventStream>,
}

impl ComponentSet {
    /// 三样必给，其余字段填内核的空实现；调用方按需改字段
    pub fn new(
        model: Arc<dyn ModelSelector>,
        context: Arc<dyn ContextManagerFactory>,
        prompt: Arc<dyn Prompt>,
    ) -> Self {
        Self {
            model,
            context,
            prompt,
            recorder: Arc::new(InMemoryRecorder::default()),
            stats: Arc::new(MemoryStats::default()),
            tools: Arc::new(ToolRegistry::new()),
            artifacts: Arc::new(MemoryArtifactStore::default()),
            hooks: SharedHooks::new(Arc::new(HookEngine::new(Vec::new()))),
            // 空规则集：没有 deny / ask，一切按默认放行
            permission: Arc::new(Mutex::new(PermissionEngine::from_parts(
                RuleSet::default(),
                std::path::Path::new("."),
                Vec::new(),
                false,
            ))),
            execution: Arc::new(ExecutionResources::without_capabilities()),
            // 身份占位：产品按 scope / agent 换成会话的事件流
            sink: Arc::new(AgentEventStream::new(STANDALONE_SCOPE_ID, "main")),
        }
    }
}

// ─── 按路由解析 ────────────────────────────────────────────────────────

/// 这一步路由给内核的模型：名字、接口与上下文预算。Turn 开始与每个 step 边界
/// 各解析一次（loop_runner::resolve_step_model）；模型切换落地后也解析一次，
/// 用来立刻广播新预算
#[derive(Clone)]
pub struct RoutedModel {
    pub model: String,
    pub api: Arc<dyn crate::model::ModelApi>,
    pub context_budget_tokens: u32,
    /// 当前步模型是否接受图片输入（工具层据此分流 read_file 的图片通道）
    pub has_vision: bool,
}

impl ComponentSet {
    /// 按关联键问选择器要模型，窗口取模型声明、配置上限只能往小收。
    /// 路由失败交回业务给的那句原因（含可用模型清单）——内核不自己编一句，也不
    /// 产出「没有接口」的半份路由：解析不出就没有这一步，组装与调用都不发生
    pub fn resolve_model(
        &self,
        agent_key: &str,
        context_max_tokens: Option<u32>,
    ) -> Result<RoutedModel, String> {
        let route = match self.model.resolve(agent_key) {
            Ok(route) => route,
            Err(failure) => {
                tracing::warn!(
                    model = %failure.requested,
                    %failure.message,
                    "模型路由失败"
                );
                return Err(failure.message);
            }
        };
        let context_budget_tokens = effective_context_budget_tokens(
            Some(route.capabilities.context_window),
            context_max_tokens,
        );
        Ok(RoutedModel {
            model: route.name,
            api: route.api,
            context_budget_tokens,
            has_vision: route.capabilities.input.image,
        })
    }
}

// ─── 共享句柄 ──────────────────────────────────────────────────────────

/// 组件集的持有方式：读锁只护「当前是哪一份」，读到的内容永不原地改。
/// 每个 Turn 开始时 load 一张快照，Turn 内稳定；replace 之后下一个 Turn 才生效
pub type ComponentHandle = Arc<RwLock<Arc<ComponentSet>>>;

pub fn handle(components: ComponentSet) -> ComponentHandle {
    Arc::new(RwLock::new(Arc::new(components)))
}

/// 取当前那一份（克隆 Arc，锁只在这一瞬间；克隆出来的 Arc 可以跨 await，守卫不能）
pub fn load(handle: &ComponentHandle) -> Arc<ComponentSet> {
    handle
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

/// 整份换掉：已取走旧快照的那一轮照旧用完，下一个 Turn 读到的是这一份
pub fn replace(handle: &ComponentHandle, components: Arc<ComponentSet>) {
    *handle.write().unwrap_or_else(|error| error.into_inner()) = components;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 换过之后 load 交回新的一份；换之前取走的那份不受影响（Turn 内用的就是那份）
    #[test]
    fn replace_swaps_what_load_returns_without_mutating_earlier_reads() {
        let empty = || {
            ComponentSet::new(
                Arc::new(crate::tests::TestSelector::empty()),
                Arc::new(crate::tests::TestContextFactory),
                Arc::new(crate::tests::TestPrompt::default()),
            )
        };
        let handle = handle(empty());
        let before = load(&handle);
        assert!(Arc::ptr_eq(&before, &load(&handle)), "没换过就是同一个 Arc");

        replace(&handle, Arc::new(empty()));
        assert!(!Arc::ptr_eq(&before, &load(&handle)), "换过就是新的一份");
    }

    /// 路由失败原样交回业务给的那句原因（点名请求的模型 + 可用清单），不产出
    /// 一份没有接口的路由
    #[test]
    fn a_failed_route_returns_the_reason_the_selector_gave() {
        struct NoModel;

        impl ModelSelector for NoModel {
            fn resolve(
                &self,
                _: &str,
            ) -> Result<crate::model::Model, crate::agent::runtime::ResolveFailure> {
                Err(crate::agent::runtime::ResolveFailure {
                    requested: "ghost".into(),
                    capabilities: None,
                    message: "模型 'ghost' 未注册（没有端点声明它）；可用的模型：mock-1".into(),
                })
            }
        }
        let components = ComponentSet::new(
            Arc::new(NoModel),
            Arc::new(crate::tests::TestContextFactory),
            Arc::new(crate::tests::TestPrompt::default()),
        );

        assert_eq!(
            components.resolve_model("", None).err(),
            Some("模型 'ghost' 未注册（没有端点声明它）；可用的模型：mock-1".to_string()),
            "失败原因不能丢在日志里"
        );
    }
}
