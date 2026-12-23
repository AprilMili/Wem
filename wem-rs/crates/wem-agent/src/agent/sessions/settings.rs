//! SessionSettings — 产品设置：[agent] 段里会话要的那部分（额度、空闲超时、
//! 上下文管理器的配置与工具声明预算、harness 预设、钩子配置、shell）。热重载整份换。
//!
//! 钩子引擎另有共享句柄（core 的 SharedHooks）：这里只放钩子配置的来源，
//! 装配与热重载时由它造引擎放进句柄，不另存一份引擎。
//! 模型目录不在这里，在 catalog::snapshot。

use std::sync::{Arc, RwLock};

use wem_agent_core::agent::runtime::{ContextManagerConfig, DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS};

use crate::agent::config::ContextLimits;
use crate::agent::hook::HookConfig;
use crate::agent::sessions::harness::HarnessConfigTable;

/// 一次替换的全部内容：改产品设置就是换这一整份
#[derive(Debug, Clone)]
pub struct SessionSettings {
    /// 钩子配置：装配与热重载时翻成引擎（core 的 HookEngine）放进共享句柄
    pub hooks: Vec<HookConfig>,
    /// 主 agent 名下的子 agent 池上限（待机 + 休眠都算）
    pub max_sub_agents: usize,
    /// 空闲多久释放内存（秒）：子 agent 空闲休眠与会话闲置卸载共用
    pub idle_timeout_secs: u64,
    /// 主/子 agent 的上下文额度；未设置时跟随模型窗口
    pub context_limits: ContextLimits,
    /// 上下文管理器的配置（[agent].context）：每个 agent 出生时拿一份，热重载经
    /// 内核的 reconfigure 推给已在内存里的
    pub context: ContextManagerConfig,
    /// Tool schema 的软预算（[agent].tool_schema_budget）：每个 agent 出生时记进档案
    pub tool_schema_budget_tokens: u32,
    /// harness 配置表：名字 → 一套具名的装配预设，spawn_agent 的 harness 参数按名读它
    pub harness: HarnessConfigTable,
    /// shell_exec 起命令用的解释器（[agent].shell）；None = 平台默认。
    /// 每个会话装配执行器时按它解析一次，工具说明按启动时那一份写
    pub shell: Option<String>,
    /// 新建会话的默认 Run 预算（[agent].budget_tokens）；None = 不限。会话创建时显式给的优先
    pub budget_tokens: Option<u64>,
}

impl Default for SessionSettings {
    fn default() -> Self {
        Self {
            hooks: Vec::new(),
            max_sub_agents: 10,
            idle_timeout_secs: 300,
            context_limits: ContextLimits::default(),
            context: ContextManagerConfig::default(),
            tool_schema_budget_tokens: DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS,
            harness: HarnessConfigTable::default(),
            shell: None,
            budget_tokens: None,
        }
    }
}

/// 设置的持有方式：读锁只护住「当前是哪个 Arc」，读到的内容永不原地改
pub type SessionSettingsHandle = Arc<RwLock<Arc<SessionSettings>>>;

pub fn handle(settings: SessionSettings) -> SessionSettingsHandle {
    Arc::new(RwLock::new(Arc::new(settings)))
}

/// 取当前设置（克隆 Arc，锁只在这一瞬间）
pub fn load(handle: &SessionSettingsHandle) -> Arc<SessionSettings> {
    handle
        .read()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

/// 整份换掉：读的一方要么全旧、要么全新
pub fn replace(handle: &SessionSettingsHandle, settings: SessionSettings) {
    *handle.write().unwrap_or_else(|error| error.into_inner()) = Arc::new(settings);
}
