//! AgentComm — Agent 通信状态（WS client/session/event/pending）
//!
//! 持有 daemon 连接、当前 session、event receiver、以及所有 pending 标记
//! （handle_key 是 sync，tick 异步消耗 pending）。

use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::sync::broadcast;

use wem_protocol::wire::agent::event::AgentEvent;

use crate::app::input::EditBuffer;
use crate::daemon_api::DaemonApi;

/// 待审批的权限请求上下文（供 CLI 渲染 y/a/n 提示）
#[derive(Debug, Clone)]
pub struct PendingPermission {
    /// PermissionRequired 事件里的全局唯一审批 id；回执必须原样带回
    pub approval_id: String,
    /// 工具名（事件字段直取，不再从说明文案里解析）
    pub tool_name: String,
    /// 调用参数（卡片里渲染 command / path 等关键字段——用户盲批的最小信息）
    pub args: serde_json::Value,
    pub message: String,
    /// 引擎为什么问（规则命中 / 安全检查 / 无规则兜底）：风险标注由它派生，
    /// 客户端不按参数名自己猜
    pub reason: wem_protocol::wire::agent::permission::DecisionReasonView,
    pub suggestions: Vec<wem_protocol::wire::agent::permission::RuleUpdateView>,
    /// 卡片弹出时刻：最初一小段窗口（APPROVAL_GRACE）忽略按键——用户打字
    /// 途中的回车不该被当成「允许高危操作」。人的按键间隔 50-150ms，残留
    /// 击键不能算「用户已交互」（Claude Code 有同款窗口）
    pub shown_at: Instant,
    /// 查看完整参数（Ctrl+O）：卡片默认截到卡宽，展开后按卡宽折行铺开全文——
    /// 安全审查要能看到待批的原始命令，不能只给几十列
    pub expanded: bool,
}

impl PendingPermission {
    /// 测试用：不带审批 id 的卡片（生产路径一律由 PermissionRequired 事件带
    /// approval_id 构造）
    #[cfg(test)]
    pub fn new(
        tool_name: String,
        args: serde_json::Value,
        message: String,
        reason: wem_protocol::wire::agent::permission::DecisionReasonView,
        suggestions: Vec<wem_protocol::wire::agent::permission::RuleUpdateView>,
    ) -> Self {
        Self::with_approval_id(String::new(), tool_name, args, message, reason, suggestions)
    }

    /// 由 PermissionRequired 事件构造：保留 approval_id 供回执精确路由。
    pub fn with_approval_id(
        approval_id: String,
        tool_name: String,
        args: serde_json::Value,
        message: String,
        reason: wem_protocol::wire::agent::permission::DecisionReasonView,
        suggestions: Vec<wem_protocol::wire::agent::permission::RuleUpdateView>,
    ) -> Self {
        Self {
            approval_id,
            tool_name,
            args,
            message,
            reason,
            suggestions,
            shown_at: Instant::now(),
            expanded: false,
        }
    }
}

/// 待回答的提问（ask_user；浮层逐题选择，最后一题确认后整批提交）
///
/// 这个结构同时是提问面板的唯一事实源：面板显不显示、输入框让不让位、
/// 按键归谁、底行给什么提示，全部读它有没有、处在哪个阶段——不再由 phase
/// 另记一份（两份判据曾漂移出「phase 说在提问、面板与输入框却都是空的」的
/// 死态：提交时先把 ctx 清掉、发送失败又只写回 phase）
#[derive(Debug, Clone)]
pub struct PendingQuestion {
    pub questions: Vec<wem_protocol::wire::agent::event::UserQuestionView>,
    /// 当前题号
    pub current: usize,
    /// 当前题内的光标：0..=options.len()。== options.len() 是客户端自动追加的
    /// 「其它…」项（自由文本）
    pub cursor: usize,
    /// 每题选中的选项索引（多选可多个；「其它」不在其中，见 custom）
    pub selected: Vec<Vec<usize>>,
    /// 每题的「其它」自由文本编辑位（None = 未用「其它」）
    pub custom: Vec<Option<EditBuffer>>,
    /// 正在输入「其它」自由文本（焦点在文本框）
    pub typing: bool,
    /// 非阻塞自动解决窗口（毫秒）；到点未答则按下标 0（推荐项）自动提交
    pub auto_resolution_ms: Option<u64>,
    /// 自动解决的截止时刻（创建时记；用 Instant 便于 tick 比较）
    pub auto_resolve_at: Option<Instant>,
    /// 用户已有任何交互 → 暂停自动解决（对标 Codex 的 snooze）
    pub interacted: bool,
    /// 已作答、待发送（Some = 用户已决策，tick 消费发送）。**答案落在这里而不是
    /// 清掉 ctx**：发送失败时把标记去掉就回到作答态（面板与答案都还在，用户
    /// 可再提交），成功才清整个 ctx——「已作答待发送」与「答题中」共用一个
    /// 数据，面板的存续跟着它走
    pub submitted: Option<QuestionAnswer>,
    /// 最后一题按过一次 Enter：答案已锁定，再按一次才发出去。误发一次整个提问
    /// 就作废了（实际发生过），多按一键是便宜的保险；任何其它交互都撤销它
    pub confirm_armed: bool,
}

impl PendingQuestion {
    /// 由事件或会话快照起一张空的提问面板（断线 / 滞后 / TUI 重启后，挂起的
    /// 提问只剩快照这一个来源）。两处都只带「问了什么、自动解决窗口多长」——
    /// 现场一律从题目起点开始，用户尚未作答的部分本来就没有记录可言
    pub fn from_snapshot(
        questions: Vec<wem_protocol::wire::agent::event::UserQuestionView>,
        auto_resolution_ms: Option<u64>,
    ) -> Self {
        let n = questions.len();
        Self {
            questions,
            current: 0,
            cursor: 0,
            selected: vec![Vec::new(); n],
            custom: vec![None; n],
            typing: false,
            auto_resolution_ms,
            // 截止时刻从重建这一刻起算：原起点没进快照，早就算不准了
            auto_resolve_at: auto_resolution_ms
                .map(|ms| Instant::now() + Duration::from_millis(ms)),
            interacted: false,
            submitted: None,
            confirm_armed: false,
        }
    }

    /// 当前题的「其它」项下标（= 选项数）
    pub fn other_index(&self) -> usize {
        self.questions
            .get(self.current)
            .map(|q| q.options.len())
            .unwrap_or(0)
    }

    /// 当前题是否多选
    pub fn multi_select(&self) -> bool {
        self.questions
            .get(self.current)
            .is_some_and(|q| q.multi_select)
    }

    /// 整批答案（按 id 映射；空题为未答）
    pub fn build_answers(&self) -> Vec<wem_protocol::wire::agent::event::QuestionAnswerView> {
        self.questions
            .iter()
            .enumerate()
            .map(
                |(i, q)| wem_protocol::wire::agent::event::QuestionAnswerView {
                    id: q.id.clone(),
                    selected: self.selected.get(i).cloned().unwrap_or_default(),
                    custom: self.custom_text(i),
                },
            )
            .collect()
    }

    /// 第 i 题的「其它」自由文本（None = 未用；取顶层 text，丢弃光标）
    fn custom_text(&self, i: usize) -> Option<String> {
        self.custom
            .get(i)
            .and_then(|c| c.as_ref())
            .map(|f| f.text.clone())
    }

    /// 自动解决：给每道尚无答案的题按下标 0（推荐项）填上，返回整批答案
    pub fn auto_resolve_answers(
        &self,
    ) -> Vec<wem_protocol::wire::agent::event::QuestionAnswerView> {
        self.questions
            .iter()
            .enumerate()
            .map(|(i, q)| {
                let selected = self.selected.get(i).cloned().unwrap_or_default();
                let custom = self.custom_text(i);
                let answered = !selected.is_empty() || custom.is_some();
                wem_protocol::wire::agent::event::QuestionAnswerView {
                    id: q.id.clone(),
                    selected: if answered { selected } else { vec![0] },
                    custom,
                }
            })
            .collect()
    }

    /// 未答题数（含当前题）：既没选项也没「其它」文本的题。面板标题与
    /// 「再次提交」键位行都报它；自动解决也按同一判据决定哪题要填推荐项
    pub fn unanswered_count(&self) -> usize {
        (0..self.questions.len())
            .filter(|&i| {
                self.selected.get(i).is_none_or(|s| s.is_empty())
                    && self.custom.get(i).is_none_or(|c| c.is_none())
            })
            .count()
    }
}

/// 提问的提交结果（按键 / 自动解决置位，提交时发给 daemon）。
/// 三态与 QuestionResolution 一一对应——超时按推荐项继续不是用户的决定，
/// 不能混进「用户作答」那一态
#[derive(Debug, Clone)]
pub enum QuestionAnswer {
    /// 用户作答
    Picked(Vec<wem_protocol::wire::agent::event::QuestionAnswerView>),
    /// 超时：按推荐项继续（答案里有内容，但结束原因不是用户决定的）
    Auto(Vec<wem_protocol::wire::agent::event::QuestionAnswerView>),
    /// 用户放弃
    Dismissed,
}

impl PendingPermission {
    /// 提取建议规则（引擎为所有 Ask 生成）：a 键落为 allow、d 键落为 deny——
    /// 同一规则值，用户按键决定方向
    pub fn suggested_rule(&self) -> Option<wem_protocol::wire::agent::permission::RuleValueView> {
        use wem_protocol::wire::agent::permission::{BehaviorView, RuleUpdateView};
        for s in &self.suggestions {
            if let RuleUpdateView::AddRules {
                behavior, rules, ..
            } = s
                && *behavior == BehaviorView::Allow
                && !rules.is_empty()
            {
                return Some(rules[0].clone());
            }
        }
        None
    }
}

/// 待发送的输入：目标 + 文本。输入框回车把草稿交给它，tick 消费落到 WS。
/// 目标是输入栏当前跟的视图——观察子 agent 时发给它，否则发给主 agent
#[derive(Debug, Clone)]
pub struct Outgoing {
    /// None = 主 agent；Some(agent) = 子 agent（id 或名字）
    pub agent: Option<String>,
    pub text: String,
}

/// 排队中的一条输入。来源与档位由服务端在 InputQueued 事件里给出——
/// 排队区据此说明「这是什么、什么时候生效」，撤回只对用户输入开放
#[derive(Debug, Clone)]
pub struct QueuedInput {
    pub id: String,
    pub text: String,
    pub source: wem_protocol::wire::agent::run::InboundSourceView,
    pub delivery: wem_protocol::wire::agent::run::DeliveryMode,
}

impl Outgoing {
    /// 发给主 agent
    pub fn for_main(text: String) -> Self {
        Self { agent: None, text }
    }

    /// 发给指定子 agent
    pub fn for_sub(agent: String, text: String) -> Self {
        Self {
            agent: Some(agent),
            text,
        }
    }
}

pub struct AgentComm {
    pub client: Arc<dyn DaemonApi>,
    /// 模型清单（每条带选择串、能选的思考档、跟随下层时的生效档）
    pub models: Vec<wem_protocol::wire::agent::model::ModelEntryView>,
    pub session_id: String,
    /// 主 agent 事件订阅（启动即订、常驻不释放——后台任务完成等异步通知在
    /// 空闲时也要收；事件按会话 focus 过滤，切会话无需重订阅）
    pub rx: Option<broadcast::Receiver<AgentEvent>>,
    /// 子 agent 实时事件流（agent_id → 事件；App::new 订阅，常驻不失效）
    pub sub_rx: Option<broadcast::Receiver<(String, AgentEvent)>>,
    /// roster 推送（session_id → 名册；执行单元条数据源；App::new 订阅）
    pub roster_rx: Option<
        broadcast::Receiver<(
            String,
            wem_protocol::wire::agent::session::SessionRosterView,
        )>,
    >,

    /// 审批事件留下的界面上下文；回执本身由异步总线立即提交。
    pub pending_permission: Option<PendingPermission>,
    /// 待回答的提问（浮层状态；key_handling 推进，最后一题确认后整批提交）。
    /// 已作答待发送的状态在它自己的 submitted 字段里——同一份数据承载
    /// 「答题中 / 已答待发」两个阶段，面板的存续不另设判据
    pub pending_question: Option<PendingQuestion>,
    /// 取消起点：取消硬超时的计时起点（本地按键与 PhaseChanged(Cancelling)
    /// 都记它——别的客户端发起的取消没有本地按键那一下）
    pub cancel_started: Option<Instant>,
    /// 排队中的输入（InputQueued/InputClaimed 事件维护）——
    /// Alt+↑ 逐条撤回编辑；只有用户输入可撤回（机器事件没有「取回」语义）
    pub queued_inputs: Vec<QueuedInput>,
    /// 连接失联起始时刻（loop 进行中断联超过阈值即放弃等待，防永久卡住）
    pub disconnected_since: Option<Instant>,
    /// 连接恢复后需要重新拉取原子快照。
    pub resync_needed: bool,
    /// 空白对话里已经敲下的第一句话：会话建好、订上之后把它发出去
    pub pending_prompt: Option<String>,
}

impl AgentComm {
    pub fn new(
        client: Arc<dyn DaemonApi>,
        models: Vec<wem_protocol::wire::agent::model::ModelEntryView>,
        session_id: String,
    ) -> Self {
        // 三条事件流一次性订阅（broadcast receiver 常驻，不随 loop 重建）。
        // 主事件流必须在这里订上：空闲期的系统通知 / 用量 / 待审批不经过
        // 「用户先发一条消息」，等 ChatStarted 才订阅就会整段收不到
        let rx = client.subscribe_events();
        let sub_rx = client.subscribe_sub_events();
        let roster_rx = client.subscribe_roster();
        Self {
            client,
            models,
            session_id,
            rx: Some(rx),
            sub_rx: Some(sub_rx),
            roster_rx: Some(roster_rx),
            pending_permission: None,
            pending_question: None,
            cancel_started: None,
            queued_inputs: Vec::new(),
            disconnected_since: None,
            resync_needed: false,
            pending_prompt: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wem_protocol::wire::agent::event::{QuestionOptionView, UserQuestionView};

    fn q(id: &str, n_opts: usize, multi: bool) -> UserQuestionView {
        UserQuestionView {
            id: id.into(),
            header: id.into(),
            question: format!("{id}?"),
            detail: None,
            options: (0..n_opts)
                .map(|i| QuestionOptionView {
                    label: format!("o{i}"),
                    description: String::new(),
                })
                .collect(),
            multi_select: multi,
        }
    }

    fn ctx() -> PendingQuestion {
        PendingQuestion {
            questions: vec![q("a", 2, false), q("b", 3, true)],
            current: 0,
            cursor: 0,
            selected: vec![Vec::new(), Vec::new()],
            custom: vec![None, None],
            typing: false,
            auto_resolution_ms: None,
            auto_resolve_at: None,
            interacted: false,
            submitted: None,
            confirm_armed: false,
        }
    }

    /// 回执按 id 映射回问题（不是按下标）——跳题 / 部分回答不错位
    #[test]
    fn build_answers_maps_by_id() {
        let mut c = ctx();
        c.selected[0] = vec![1];
        c.custom[1] = Some(EditBuffer {
            text: "自定义".into(),
            cursor: "自定义".len(),
            wrap_w: 0,
        });
        let a = c.build_answers();
        assert_eq!(a[0].id, "a");
        assert_eq!(a[0].selected, vec![1]);
        assert_eq!(a[0].custom, None);
        assert_eq!(a[1].id, "b");
        assert_eq!(a[1].custom.as_deref(), Some("自定义"));
    }

    /// 自动解决：已答的题保留，未答的题按下标 0（推荐项）填上
    #[test]
    fn auto_resolve_fills_recommended() {
        let mut c = ctx();
        c.selected[0] = vec![1];
        let a = c.auto_resolve_answers();
        assert_eq!(a[0].selected, vec![1], "已答保留");
        assert_eq!(a[1].selected, vec![0], "未答按下标 0 填");
    }

    /// 未答题数：「没选项也没「其它」文本」才算——用了「其它」就不再需要推荐项
    #[test]
    fn unanswered_counts_only_empty_questions() {
        let mut c = ctx();
        assert_eq!(c.unanswered_count(), 2, "两题都空");
        c.selected[0] = vec![1];
        assert_eq!(c.unanswered_count(), 1, "选了一项就不再算未答");
        c.custom[1] = Some(EditBuffer::new());
        assert_eq!(c.unanswered_count(), 0, "「其它」文本也是答案");
    }

    /// 「其它」项的下标 = 选项数（客户端自动追加，模型不写）
    #[test]
    fn other_index_is_options_len() {
        assert_eq!(ctx().other_index(), 2, "a 题 2 选项 → 「其它」下标 2");
    }

    // ─── 启动即订阅 ────────────────────────────────────────

    /// 三条事件流在 AgentComm 构造时就订上：主事件流等「用户先发一条消息」
    /// 才订，接续 / 重启后的待审批、收尾、系统通知、用量整段都收不到
    #[tokio::test]
    async fn event_streams_subscribed_at_startup() {
        let app = crate::tests::test_app().await;
        assert!(app.agent.rx.is_some(), "主事件流启动即就绪");
        assert!(app.agent.sub_rx.is_some(), "子 agent 流启动即就绪");
        assert!(app.agent.roster_rx.is_some(), "roster 推送启动即就绪");
    }
}
