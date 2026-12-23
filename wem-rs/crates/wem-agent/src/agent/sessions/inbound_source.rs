//! 产品自己的入站来源词汇：用户、后台任务、另一个 agent 的消息、定时器、系统。
//!
//! 内核（core 的 InboundSource）只按两件事用它：排队的优先级与日志里的种类名。
//! 种类有哪几档、模型侧前缀怎么拼、出线（wem-protocol 的 InboundSource）是什么
//! 形状、来源定下什么消息身份——都在业务这一侧。

use wem_agent_core::agent::inbox::{DeliveryTiming, InputOrigin, QueuedInput};
use wem_agent_core::agent::message::AgentMessage;
use wem_agent_core::model::vocabulary::ContentBlock;

use crate::agent::message_label;

/// 入站消息的来源
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundSource {
    /// 用户输入（唯一可撤回、可编辑的来源）
    User,
    /// 后台任务完成 / 失败
    Task { id: String },
    /// 后台任务的周期进度（只在有新增输出时报；不唤醒空闲 agent）
    TaskProgress { id: String },
    /// 子 agent 发给主 agent 的消息（主动消息或状态通知）
    SubAgent { id: String, name: String },
    /// 定时唤醒（agent 自己设的提醒）
    Timer,
    /// 系统提示（hook、错误、环境变化）
    System,
}

impl InboundSource {
    /// 模型侧来源前缀（措辞归业务，空串 = 不加前缀）：让模型知道那句话是谁说的
    pub fn label(&self) -> String {
        match self {
            Self::User => String::new(),
            Self::Task { id } => format!("[task {id}]"),
            Self::TaskProgress { id } => format!("[task {id} progress]"),
            Self::SubAgent { name, .. } => format!("[sub agent {name}]"),
            Self::Timer => "[timer]".to_string(),
            Self::System => "[system]".to_string(),
        }
    }

    /// 来源 → 消息记录里的一条消息：角色与种类由来源定，正文由调用方给（已带来源前缀）。
    /// 客户端那份同名映射在 wem-protocol 的 InboundSourceView::message（实时投影用）
    pub fn message(&self, text: String) -> AgentMessage {
        match self {
            Self::User => AgentMessage::user_blocks(vec![ContentBlock::Text { text }]),
            Self::Task { .. } => AgentMessage::custom(message_label::TASK, text),
            Self::TaskProgress { .. } => AgentMessage::custom(message_label::TASK_PROGRESS, text),
            Self::SubAgent { .. } => AgentMessage::custom(message_label::SUB_AGENT_REPORT, text),
            Self::Timer => AgentMessage::custom(message_label::TIMER, text),
            Self::System => AgentMessage::notice(text),
        }
    }
}

impl InboundSource {
    /// 队列内排序权重：越小越先被消费。
    ///
    /// 任务完成与定时唤醒排最前——它们是模型正在等的「答案」，越早进上下文
    /// 越好；用户输入其次（同一边界内才比先后，抢占不存在）；子 agent 汇报
    /// 再次，系统提示最后
    pub fn priority(&self) -> u8 {
        match self {
            Self::Task { .. } | Self::Timer => 0,
            Self::User => 1,
            // 进度是过程信息：排在用户输入之后——它不该把人的话挤到后面
            Self::TaskProgress { .. } => 2,
            Self::SubAgent { .. } => 3,
            Self::System => 4,
        }
    }

    /// 种类名：线上那几档的词根（出线投影按它查表），内核不解释它
    pub fn kind(&self) -> &str {
        match self {
            Self::User => "user",
            Self::Task { .. } => "task",
            Self::TaskProgress { .. } => "task_progress",
            Self::SubAgent { .. } => "sub_agent",
            Self::Timer => "timer",
            Self::System => "system",
        }
    }

    /// 有身份的那几档：任务 / 进度带任务 id，另一个 agent 的汇报带它的 id
    pub fn id(&self) -> Option<&str> {
        match self {
            Self::Task { id } | Self::TaskProgress { id } | Self::SubAgent { id, .. } => Some(id),
            Self::User | Self::Timer | Self::System => None,
        }
    }

    /// 只有另一个 agent 的汇报带显示名；无名 agent 就是没有，不写成空串
    pub fn display_name(&self) -> Option<&str> {
        match self {
            Self::SubAgent { name, .. } if !name.is_empty() => Some(name),
            _ => None,
        }
    }

    /// 翻成内核要的排队条目：优先级、时机与来源事实在这一步算好，
    /// 内核只认「一条输入 + 优先级 + 时机」
    pub fn queued(&self, message: AgentMessage, timing: DeliveryTiming) -> QueuedInput {
        QueuedInput {
            message,
            priority: self.priority(),
            timing,
            origin: InputOrigin {
                kind: self.kind().to_string(),
                id: self.id().map(str::to_string),
                display_name: self.display_name().map(str::to_string),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::InboundSource;
    use wem_agent_core::agent::message::MessageKind;
    use wem_agent_core::model::vocabulary::Role;

    use crate::agent::message_label;

    /// 种类名就是出线查表的键（daemon 的投影按它认）；改词会静默落进兜底档
    #[test]
    fn kind_names_are_the_words_the_wire_projection_looks_up() {
        let cases = [
            (InboundSource::User, "user"),
            (InboundSource::Task { id: "bg-1".into() }, "task"),
            (
                InboundSource::TaskProgress { id: "bg-1".into() },
                "task_progress",
            ),
            (
                InboundSource::SubAgent {
                    id: "sub-1".into(),
                    name: "worker".into(),
                },
                "sub_agent",
            ),
            (InboundSource::Timer, "timer"),
            (InboundSource::System, "system"),
        ];
        for (source, kind) in cases {
            assert_eq!(source.kind(), kind);
        }
    }

    /// 子 agent 汇报：模型侧前缀带名字，消息记录的种类是业务的 Custom 标签（落库串不变）
    #[test]
    fn a_sub_agent_report_keeps_its_prefix_and_message_identity() {
        let source = InboundSource::SubAgent {
            id: "sub-1".into(),
            name: "worker".into(),
        };
        assert_eq!(source.label(), "[sub agent worker]");

        let message = source.message("[sub agent worker] 干完了".into());
        assert_eq!(
            message.kind(),
            &MessageKind::Custom(message_label::SUB_AGENT_REPORT.into())
        );
        assert_eq!(message.role(), Role::User);
    }

    /// 任务与定时器的消息各带各的标签（与协议侧那套词同一个词根），系统提示是
    /// 内核的 Notice 档
    #[test]
    fn machine_sources_carry_their_own_kind_labels() {
        let task = InboundSource::Task { id: "bg-1".into() };
        assert_eq!(
            task.message("完成".into()).kind(),
            &MessageKind::Custom(message_label::TASK.into())
        );
        let progress = InboundSource::TaskProgress { id: "bg-1".into() };
        assert_eq!(
            progress.message("60%".into()).kind(),
            &MessageKind::Custom(message_label::TASK_PROGRESS.into())
        );
        assert_eq!(
            InboundSource::Timer.message("回来看看".into()).kind(),
            &MessageKind::Custom(message_label::TIMER.into())
        );
        assert_eq!(
            InboundSource::System.message("连接已恢复".into()).kind(),
            &MessageKind::Notice
        );
    }
}
