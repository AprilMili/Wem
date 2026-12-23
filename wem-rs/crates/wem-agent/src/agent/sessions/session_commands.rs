//! SessionCommandService — 会话命令面：按需装载 + 会话级命令的落点
//!
//! 会话命令需要“按需装载后执行”的公共策略；目录只负责查找，命令层负责
//! 装载和返回稳定的 NotFound/错误。RPC / TUI 直连的会话级入口也住这里：
//! 装载之后落到哪个 Session 方法、失败翻成哪种错误，都是命令自己的事。

use std::sync::Arc;

use tokio::sync::broadcast;

use wem_agent_core::model::ThinkingLevel;

use crate::agent::permission::ApprovalDecision;
use crate::agent::runtime::UserContext;

use super::registry::SessionRegistry;
use super::session::Session;
use super::types::{
    DirectoryListing, FileReadError, FileReadResult, ResolvePermissionError, SnapshotError,
    StartChatError, UpdateContextError,
};

pub struct SessionCommandService<'a> {
    manager: &'a SessionRegistry,
}

impl<'a> SessionCommandService<'a> {
    pub fn new(manager: &'a SessionRegistry) -> Self {
        Self { manager }
    }

    /// 用户命令的装载边界：不在内存就按需装载（DB 有即可），再执行。
    /// 「这条命令要不要透明装载」是命令自己的属性——由它调 load 还是
    /// live 表达，不再散落成三种手写组合
    pub async fn load(&self, session_id: &str) -> Option<Arc<Session>> {
        loop {
            if !self.manager.load_session(session_id).await {
                return None;
            }
            match self.manager.get_session(session_id) {
                Some(session) if !session.is_closing() => {
                    // 有人在用：闲置计时从这里重新起算，读命令也算
                    session.touch();
                    return Some(session);
                }
                // 闲置卸载恰好抢在装载与取句柄之间：正在关闭的会话不能接活，
                // 等那笔卸载在会话门里收尾，下一轮从库重建
                Some(_) => self.manager.wait_for_session_gate(session_id).await,
                None => return None,
            }
        }
    }

    /// 只对活着的执行现场有意义的命令（中止 / 应答审批与提问 / 取消子
    /// agent / 更新用户上下文）：会话未装载时没有可作用的现场，不装载、
    /// 直接报未找到——装载一份空 runtime 去「中止」反而掩盖调用错误
    pub fn live(&self, session_id: &str) -> Option<Arc<Session>> {
        let session = self.manager.get_session(session_id)?;
        session.touch();
        Some(session)
    }
}

impl SessionRegistry {
    // ─── 对外服务窗口（RPC / 直连的会话级入口）────────────

    pub async fn start_chat_stream(
        &self,
        id: &str,
        user_msg: String,
        request_id: Option<String>,
        delivery: Option<crate::agent::inbox::DeliveryTiming>,
        attachments: Vec<String>,
    ) -> Result<(), StartChatError> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or(StartChatError::SessionNotFound)?;
        session
            .start_chat(user_msg, request_id, delivery, attachments)
            .await
    }

    pub async fn abort_session(&self, id: &str) -> Result<(), String> {
        // 幂等：会话不在内存里就没有在跑的轮次，中止已经成立——不装载、不报错。
        // 装载一份空 runtime 去「中止」反而掩盖调用错误
        if let Some(session) = self.get_session(id) {
            session.abort().await;
        }
        Ok(())
    }

    /// 列出统一回退点（session.rewind_points RPC）
    pub async fn list_rewind_points(
        &self,
        id: &str,
    ) -> Result<Vec<crate::repo::session_repo::RewindPoint>, String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| "会话不存在".to_string())?;
        // 回退点是历史投影，需要解析整份消息记录。放到阻塞线程执行，
        // 不让大会话的 JSON 解析占住 async worker、拖慢同连接后续命令。
        tokio::task::spawn_blocking(move || session.list_rewind_points())
            .await
            .map_err(|error| format!("读取回退点失败：{error}"))?
    }

    /// 回退对话，并可选地恢复同轮编辑快照（session.rewind_conversation RPC）
    pub async fn rewind_conversation(
        &self,
        id: &str,
        point_id: &str,
        reason: &str,
    ) -> Result<(), String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| "会话不存在".to_string())?;
        session.rewind_conversation(point_id, reason).await
    }

    /// 终止长任务（session.task_terminate RPC）
    pub async fn terminate_task(&self, id: &str, task_id: &str) -> Result<bool, String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| "会话不存在".to_string())?;
        session.terminate_task(task_id).await
    }

    /// 发给指定子 agent（session.send_to_sub_agent RPC）。TUI 观察某个子 agent 时
    /// 输入的目标——与模型的 send_to_sub_agent 工具同一条落地路径（Session::
    /// send_to_sub_agent），透明分流：运行中追加指令 / 空闲派活 / 休眠唤醒。
    /// agent_id 可传 id 或名字
    pub async fn send_to_sub_agent(
        &self,
        id: &str,
        agent_id: &str,
        message: &str,
    ) -> Result<(), String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| "会话不存在".to_string())?;
        session.send_to_sub_agent(agent_id, message).await
    }

    /// 会话内历史检索（session.search RPC）
    pub async fn search_history(&self, id: &str, query: &str, limit: usize) -> Option<Vec<String>> {
        self.commands()
            .load(id)
            .await
            .map(|s| s.search_history(query, limit))
    }

    // ─── 文件系统只读视图：会话入口 ────────────────
    //
    // 文件树的校验与读取只有一份实现（`session::files` 的按文件夹那一份）；
    // 这三个只是「根与会话引擎从会话取」的入口，与按文件夹入口结果一致

    pub async fn fs_list(
        &self,
        id: &str,
        path: &str,
        offset: usize,
        limit: Option<usize>,
    ) -> Result<DirectoryListing, FileReadError> {
        self.loaded(id).await?.fs_list(path, offset, limit).await
    }

    pub async fn fs_read(&self, id: &str, path: &str) -> Result<FileReadResult, FileReadError> {
        self.loaded(id).await?.fs_read(path).await
    }

    /// 会话不在（内存与库都没有）就是找不到
    async fn loaded(&self, id: &str) -> Result<Arc<Session>, FileReadError> {
        self.commands()
            .load(id)
            .await
            .ok_or_else(|| FileReadError::NotFound(format!("会话 {id}")))
    }

    /// 读长任务输出（session.task_output RPC；offset = 增量起点）
    pub async fn read_task_output(
        &self,
        id: &str,
        task_id: &str,
        offset: Option<usize>,
    ) -> Result<Option<String>, String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| "会话不存在".to_string())?;
        session.read_task_output(task_id, offset).await
    }

    pub async fn resolve_permission(
        &self,
        id: &str,
        approval_id: &str,
        decision: ApprovalDecision,
    ) -> Result<(), ResolvePermissionError> {
        let session = self
            .commands()
            .live(id)
            .ok_or(ResolvePermissionError::SessionNotFound)?;
        session.resolve_permission(approval_id, decision).await
    }

    /// 回答提问（ask_user；RPC session.resolve_question）。
    /// reply = 答案 + 结束原因（用户作答 / 超时自动继续 / 用户放弃）
    pub async fn resolve_question(
        &self,
        id: &str,
        reply: crate::agent::tools::question::QuestionReply,
    ) -> Result<(), crate::agent::sessions::ResolveQuestionError> {
        let session = self
            .commands()
            .live(id)
            .ok_or(crate::agent::sessions::ResolveQuestionError::SessionNotFound)?;
        session.resolve_question(reply).await
    }

    pub async fn update_user_context(
        &self,
        id: &str,
        ctx: UserContext,
    ) -> Result<(), UpdateContextError> {
        let session = self
            .commands()
            .live(id)
            .ok_or(UpdateContextError::SessionNotFound)?;
        session.update_user_context(ctx).await
    }

    /// 构造 Session 订阅所需的完整初始快照。
    pub async fn session_snapshot(
        &self,
        id: &str,
    ) -> Result<super::session::SessionView, SnapshotError> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| SnapshotError::NotFound(format!("session {id}")))?;
        session.snapshot().await
    }

    pub async fn agent_snapshot(
        &self,
        id: &str,
        agent_id: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<super::session::AgentView, SnapshotError> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| SnapshotError::NotFound(format!("session {id}")))?;
        session.agent_snapshot(agent_id, cursor, limit).await
    }

    pub async fn subscribe_agent_events(
        &self,
        id: &str,
        agent_id: &str,
    ) -> Option<broadcast::Receiver<crate::agent::events::event_stream::SequencedUpdate>> {
        let stream = self
            .commands()
            .load(id)
            .await?
            .agent_stream(agent_id)
            .await?;
        Some(stream.subscribe())
    }

    pub async fn subscribe_session_metadata(
        &self,
        id: &str,
    ) -> Option<broadcast::Receiver<String>> {
        Some(self.commands().load(id).await?.subscribe_metadata())
    }

    pub async fn agent_history(
        &self,
        id: &str,
        agent_id: &str,
        cursor: Option<&str>,
        limit: usize,
    ) -> Result<crate::repo::session_repo::HistoryPage, SnapshotError> {
        self.commands()
            .load(id)
            .await
            .ok_or_else(|| SnapshotError::NotFound(format!("session {id}")))?
            .agent_history(agent_id, cursor, limit)
            .await
    }

    /// 某个成员下一步的上下文预览（agent.context）。按需装载：闲置卸载过的
    /// 会话照样看得到——只读的观察不该因为会话换出过内存就报不存在。
    /// None = 会话不存在；Err = 成员没有运行时（子 Agent 休眠中）这一类请求错误
    pub async fn agent_context(
        &self,
        id: &str,
        agent_id: &str,
    ) -> Option<Result<crate::agent::context::ContextView, String>> {
        let session = self.commands().load(id).await?;
        Some(session.context_view(agent_id).await)
    }

    /// 某个成员此刻的上下文报告（daemon 收到 ContextChanged 信号后查小数字）。
    /// None = 会话不存在；Err = 成员没有运行时这一类请求错误
    pub async fn agent_context_report(
        &self,
        id: &str,
        agent_id: &str,
    ) -> Option<Result<wem_agent_core::agent::runtime::ContextReport, String>> {
        let session = self.commands().load(id).await?;
        Some(session.context_report(agent_id).await)
    }

    pub async fn list_permissions(
        &self,
        id: &str,
    ) -> Result<crate::agent::permission::PermissionSnapshot, String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| "会话不存在".to_string())?;
        Ok(session.list_permissions().await)
    }

    /// 手动压缩。Ok 只表示已接受：摘要在后台任务里做，结果经 agent 事件流送达
    /// （成功 SystemNotice，失败 Error）；拒绝的原因在 Err 里
    pub async fn force_compact(&self, id: &str) -> Result<(), String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| "会话不存在".to_string())?;
        session.force_compact().await
    }

    /// 切换模型（agent_id 缺省 = 主 agent；子 agent 按 id 或名字寻址）。
    /// 语义见 Session::set_agent_model：下一步生效，不打断正在进行的这次模型调用
    pub async fn set_session_model(
        &self,
        id: &str,
        agent_id: Option<&str>,
        model: String,
    ) -> Result<(), String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| "会话不存在".to_string())?;
        session.set_agent_model(agent_id, model).await
    }

    /// 会话级思考档位，落库（重启后保持）；None = 跟随下层（模型 > 端点 > 全局）
    pub async fn set_session_thinking(
        &self,
        id: &str,
        thinking: Option<ThinkingLevel>,
    ) -> Result<(), String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| "会话不存在".to_string())?;
        session.set_thinking(thinking).await?;
        Ok(())
    }

    /// 清空对话（session.clear RPC）：落清空边界 + 清内存上下文，二者一次做完
    pub async fn clear_conversation(&self, id: &str) -> Result<(), String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| format!("session {id} 不存在"))?;
        session.clear_conversation().await?;
        Ok(())
    }

    /// 撤回排队输入（session.dequeue RPC；返回文本供客户端回填输入框）
    pub async fn dequeue_input(&self, id: &str, queued_id: &str) -> Result<String, String> {
        let session = self
            .commands()
            .load(id)
            .await
            .ok_or_else(|| "会话不存在".to_string())?;
        session.dequeue_input(queued_id).await
    }

    pub async fn cancel_sub_agent(&self, session_id: &str, agent_id: &str) -> Result<(), String> {
        let session = self
            .commands()
            .live(session_id)
            .ok_or_else(|| "会话不存在".to_string())?;
        session.cancel_sub_agent(agent_id).await
    }

    /// 取事件通道（便利转发，等价 get_session(id)?.event_sender()）
    pub fn get_event_sender(
        &self,
        id: &str,
    ) -> Option<crate::agent::events::event_stream::AgentEventStream> {
        self.get_session(id).map(|s| s.event_sender())
    }

    /// 补发某个成员的事件流里，seq 之后到现在的事件。纪元对不上或者隔得太久，
    /// 交回 None，调用方退回让客户端按快照重建
    pub async fn replay_agent_events(
        &self,
        id: &str,
        agent_id: &str,
        epoch: &str,
        seq: u64,
    ) -> Option<Vec<crate::agent::events::event_stream::SequencedUpdate>> {
        self.get_session(id)?
            .agent_stream(agent_id)
            .await?
            .replay_since(epoch, seq)
    }
}

#[cfg(test)]
mod tests {
    use crate::agent::config::AgentRecord;
    use crate::agent::runtime::AgentRunState;

    /// 没装载的会话没有在跑的轮次：中止幂等成立，不报「会话不存在」
    #[tokio::test]
    async fn aborting_a_session_that_is_not_loaded_succeeds() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        mgr.abort_session("never-loaded")
            .await
            .expect("没在跑也该成功");
    }

    /// 装载着的会话：中止落到当前轮的令牌上
    #[tokio::test]
    async fn aborting_a_loaded_session_cancels_its_current_turn() {
        let (mgr, _data_root) = crate::tests::registry_in_temp_dir();
        let id = mgr
            .create_session(AgentRecord::default())
            .expect("create session");
        let session = mgr.get_session(&id).unwrap();
        session
            .runtime()
            .lock()
            .await
            .set_state(AgentRunState::Running);

        mgr.abort_session(&id).await.expect("中止应成功");

        assert!(
            session.runtime().lock().await.cancel.is_cancelled(),
            "当前轮的令牌应被取消"
        );
    }
}
