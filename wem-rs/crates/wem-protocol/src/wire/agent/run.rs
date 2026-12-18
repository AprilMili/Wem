//! 输入怎么投递，一轮运行怎么收尾。

use crate::wire::agent::kind::MAIN_AGENT_ID;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::wire::agent::message::MessageView;

/// 排队等待投递的一条输入。
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct QueuedInputView {
    pub id: String,
    pub text: String,
    /// "next_step" 或 "next_turn"
    pub timing: String,
}

/// session.dequeue 的返回：撤回的那条排队输入的正文（客户端塞回输入框，
/// 让用户接着改）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DequeuedInputView {
    pub text: String,
}

/// 一轮 Run 的终态类别。它记录事实，不进入模型上下文。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RunOutcome {
    Completed,
    Cancelled,
    Failed,
}

/// 写入对话日志的 Run 终态事实。
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct RunEnded {
    pub outcome: RunOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub at: String,
}

/// 消息投递模式（忙时生效；会话空闲时两种都直接开工）。
/// 语义：两档投递时机
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, TS)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryMode {
    /// 下一个 step：模型本轮就看到（即时纠正「别动测试文件」这类）
    Steer,
    /// 下一个 loop：run 终止判定时续跑（缺省——「干完顺手把文档也更新了」）
    #[default]
    FollowUp,
}

/// 入站消息的来源。
///
/// 队列里混着用户输入、子 agent 汇报、任务完成通知、定时唤醒与系统提示——
/// 来源是结构化属性（不靠文本前缀猜）：模型侧据此打来源标记，
/// 客户端据此选渲染样式，队列据此排优先级。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InboundSourceView {
    /// 用户输入（唯一可撤回、可编辑的来源）
    User,
    /// 后台任务完成 / 失败
    Task { id: String },
    /// 后台任务的周期进度（只在有新增输出时报；不唤醒空闲 agent）
    TaskProgress { id: String },
    /// 子 agent 交回主 agent 的汇报
    SubAgent { id: String, name: String },
    /// 定时唤醒（agent 自己设的提醒）
    Timer,
    /// 系统提示（hook、错误、环境变化）
    System,
}

impl InboundSourceView {
    /// 是否在对话流里显示。机器事件（任务完成、定时唤醒）人类不想读——
    /// 它们进上下文但不进界面；用户输入与子 agent 汇报照常显示
    pub fn shown_in_chat(&self) -> bool {
        matches!(self, Self::User | Self::SubAgent { .. } | Self::System)
    }

    /// 该来源的一条入站文本消息（进历史后仍可辨来源）。
    ///
    /// 来源与消息身份（类别 + 发送者）的对应只此一份：服务端落库与客户端
    /// 实时投影都从它取，两边不会各判各的
    pub fn message(&self, text: impl Into<String>) -> MessageView {
        use crate::wire::agent::content::ContentBlockView;
        use crate::wire::agent::sender::MessageSenderView;
        let text = text.into();
        match self {
            Self::User => MessageView::user_blocks(
                MessageSenderView::agent(MAIN_AGENT_ID),
                vec![ContentBlockView::Text { text }],
            ),
            Self::Task { id } => {
                MessageView::notice(MessageSenderView::new(format!("task:{id}")), text)
            }
            Self::TaskProgress { id } => {
                MessageView::notice(MessageSenderView::new(format!("task-progress:{id}")), text)
            }
            Self::SubAgent { id, .. } => MessageView::sub_agent(MessageSenderView::agent(id), text),
            Self::Timer => MessageView::notice(MessageSenderView::new("timer"), text),
            Self::System => MessageView::notice(MessageSenderView::new("system"), text),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::InboundSourceView;
    use crate::wire::agent::message::MessageKind;

    /// 任务进度是过程信息：不进对话流（人类不想读机器心跳）。
    /// 行为（优先级、是否唤醒、来源前缀）住在内核的内部对象上，线上形状只带
    /// 「有哪些变体 + 各自的数据」——两端不各写一份同样的方法体
    #[test]
    fn task_progress_never_wakes_and_stays_out_of_chat() {
        let source = InboundSourceView::TaskProgress { id: "bg-1".into() };
        assert!(!source.shown_in_chat());
        let message = source.message("60%");
        assert_eq!(message.kind(), MessageKind::Notice);
        assert_eq!(message.sender().as_str(), "task-progress:bg-1");

        // 对照组：完成通知照常进上下文（行为在 core，线上只投影形状）
        let done = InboundSourceView::Task { id: "bg-1".into() };
        assert_eq!(done.message("完成").sender().as_str(), "task:bg-1");
    }
}
