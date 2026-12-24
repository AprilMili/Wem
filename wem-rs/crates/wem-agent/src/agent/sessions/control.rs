//! SessionControl — 工具回调面：按 session_id 把调用转给会话。
//!
//! 工具执行时只有 session_id 字符串；这里做 id → 会话的解析，具体的池操作在
//! Session（subagents.rs）。它和用它的工具同在会话域，不另立接口：只有一个
//! 实现、也不跨层时，trait 只是多一层转发。持有会话集合的共享句柄（与
//! SessionRegistry 同源），构造期即可建立

use std::sync::Arc;

use dashmap::DashMap;
use wem_agent_core::model::ThinkingLevel;

use super::harness::HarnessSource;
use super::session::{RosterEntry, Session};

/// 工具回调路由：按 session_id 把调用转给 Session。
pub(crate) struct SessionControl(pub(crate) Arc<DashMap<String, Arc<Session>>>);

fn session_of(map: &DashMap<String, Arc<Session>>, id: &str) -> Option<Arc<Session>> {
    map.get(id).map(|e| e.value().clone())
}

impl SessionControl {
    pub(crate) async fn spawn_sub_agent(
        &self,
        session_id: &str,
        task: &str,
        tools: Option<Vec<String>>,
        name: Option<String>,
        harness: Option<HarnessSource>,
    ) -> Result<String, String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        s.spawn_sub_agent(task, tools, name, harness).await
    }

    /// 改一个子 agent 的模型与思考档；下一步生效。至少给一项由 Session 判
    pub(crate) async fn configure_sub_agent(
        &self,
        session_id: &str,
        target: &str,
        model: Option<String>,
        thinking: Option<ThinkingLevel>,
    ) -> Result<(), String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        s.configure_sub_agent(target, model, thinking).await
    }

    pub(crate) async fn release_sub_agent(
        &self,
        session_id: &str,
        agent_id: &str,
    ) -> Result<(), String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        s.release_sub_agent(agent_id).await
    }

    pub(crate) async fn cancel_sub_agent(
        &self,
        session_id: &str,
        agent_id: &str,
    ) -> Result<(), String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        s.stop_sub_agent(agent_id).await
    }

    pub(crate) async fn spawn_copy_agent(
        &self,
        session_id: &str,
        task: &str,
        tools: Option<Vec<String>>,
        name: Option<String>,
        harness: Option<HarnessSource>,
    ) -> Result<String, String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        s.spawn_copy_agent(task, tools, name, harness).await
    }

    pub(crate) async fn fork_current(&self, session_id: &str) -> Result<String, String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        s.fork_current().await
    }

    pub(crate) async fn send_to_sub_agent(
        &self,
        session_id: &str,
        target_id: &str,
        message: &str,
    ) -> Result<(), String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        s.send_to_sub_agent(target_id, message).await
    }

    pub(crate) async fn send_to_main(
        &self,
        session_id: &str,
        from_id: &str,
        message: &str,
    ) -> Result<(), String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        if from_id == crate::agent::sessions::MAIN_AGENT_ID {
            return Err("主 agent 不能使用 send_to_main".to_string());
        }
        s.sub_send_to_main(from_id, message).await
    }

    /// 启用或禁用某个 agent 的可选来源；下一个 Step 的工具声明面生效
    pub(crate) async fn set_source_enabled(
        &self,
        session_id: &str,
        agent_id: &str,
        source_id: &str,
        enabled: bool,
    ) -> Result<(), String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        s.set_source_enabled(agent_id, source_id, enabled).await
    }

    /// 列出子 agent：走会话自己的成员表（roster），不经 task 域——
    /// 子 agent 是对话伙伴，与后台命令/进程的生命周期不同
    pub(crate) async fn list_agents(&self, session_id: &str) -> Result<Vec<RosterEntry>, String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        Ok(s.roster().await.sub_agents)
    }

    /// 子 agent 池占用（已用, 上限）。agent_list 据此在接近上限时提醒释放——
    /// 提醒只在模型主动看名单时出现，不打断它的工作
    pub(crate) async fn agent_pool_usage(
        &self,
        session_id: &str,
    ) -> Result<(usize, usize), String> {
        let s = session_of(&self.0, session_id).ok_or_else(|| "会话不存在".to_string())?;
        Ok(s.sub_pool_usage())
    }
}
