//! 消息模型 — 对话消息的统一表示
//!
//! 整个文件夹的地基：内核、daemon、TUI、Web 前端都用这几个类型描述「一条消息」。
//!
//! ## 结构
//!
//! 一条消息（MessageView）= 角色 + 语义类别 + 内容块 + 时间戳。清空、回退和
//! 运行结束是历史索引操作，不属于 MessageView。
//!
//! 这里是消息的接口形状：出线的那一份。内核自己用的是另一份（wem-agent-core 的
//! AgentMessage：角色 + 种类 + 内容块，没有时间戳——时刻属于持久层），由 daemon
//! 在出线处投影成这一份。内容块各有一份：内核那份在 wem-agent-core 的
//! vocabulary，这里的是线上那一份。
//!
//! 发给模型的那份（ModelMessage：角色 + 内容块）是投影产物，在 vocabulary 的
//! model_message。两份结构体之间的翻译就是投影本身。
//!
//! ## 角色、类别与内容块
//!
//! 角色（MessageRole）只有用户与助手两种，它是模型协议的硬要求。类别（MessageKind）
//! 是字符串标签：机制上要辨的三档有常量（conversation / compact / notice），其余
//! 是业务自己的标签原文（sub_agent、task 这些），线上不解释它。
//!
//! ## 构造纪律
//!
//! 角色与内容块的搭配只有一条规律（ContentBlockView::fits_role）：思考与工具调用
//! 只能在助手侧，工具结果只能在用户侧。它由唯一构造入口（impl MessageView 的各
//! 构造函数）守着，字段不开放；改写历史（截断正文、丢过程块、修工具配对）走
//! content_mut，它不改角色。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::wire::agent::content::ContentBlockView;

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .min(i64::MAX as u128) as i64
}

/// 这条消息在模型那一侧算谁的。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
}

/// 消息在上下文里的语义类别，线上就是那个字符串标签。
///
/// 机制上要辨的三档有固定词（conversation / compact / notice）；业务自己的标签
/// 原样透传，界面按它分呈现，协议不认识具体有哪些。
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, TS)]
#[serde(transparent)]
pub struct MessageKind(String);

impl MessageKind {
    pub const CONVERSATION: &'static str = "conversation";
    pub const COMPACT: &'static str = "compact";
    pub const NOTICE: &'static str = "notice";
    /// 子 agent 交回的报告
    pub const SUB_AGENT: &'static str = "sub_agent";
    /// 后台任务完成 / 失败
    pub const TASK: &'static str = "task";
    /// 后台任务的周期进度
    pub const TASK_PROGRESS: &'static str = "task_progress";
    /// 定时唤醒
    pub const TIMER: &'static str = "timer";

    pub fn new(label: impl Into<String>) -> Self {
        Self(label.into())
    }

    pub fn label(&self) -> &str {
        &self.0
    }

    /// 是不是这一档标签（与常量比，避免到处写字符串字面量）
    pub fn is(&self, label: &str) -> bool {
        self.0 == label
    }

    /// 是否属于用户可见的对话历史：压缩摘要是折叠历史的替身，不算
    pub fn is_history_visible(&self) -> bool {
        !self.is(Self::COMPACT)
    }
}

impl std::fmt::Display for MessageKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl From<&str> for MessageKind {
    fn from(label: &str) -> Self {
        Self(label.to_string())
    }
}

/// 一条 Agent 信息。消息窗口与上下文快照都只使用这个结构。
// 字段私有：角色与内容块能不能搭配，由下面各构造函数说了算（见文件头
// 「构造纪律」）；反序列化不设防——历史数据按当时写下的样子还原
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct MessageView {
    /// 模型那一侧的说话人。
    role: MessageRole,
    /// 消息在上下文中的语义类别。
    kind: MessageKind,
    content: Vec<ContentBlockView>,
    /// UTC Unix 毫秒。用于排序、时间范围筛选和索引；展示层负责转本地时间。
    #[ts(type = "number")]
    created_at_ms: i64,
}

impl MessageView {
    // ─── 构造 ─────────────────────────────────────────────
    //
    // 每个类别一个入口，角色与内容形状在入口处配好。角色只有用户与助手两种：
    // 注入类（提示、业务标签、压缩摘要）都在用户侧。

    /// 用户输入的正文
    pub fn user(text: impl Into<String>) -> Self {
        Self::user_blocks(vec![ContentBlockView::Text { text: text.into() }])
    }

    /// 用户消息的块式形态（正文 + 附件图片，或工具结果）
    pub fn user_blocks(blocks: Vec<ContentBlockView>) -> Self {
        Self::build(
            MessageRole::User,
            MessageKind::new(MessageKind::CONVERSATION),
            blocks,
        )
    }

    /// 助手回复的正文
    pub fn assistant(text: impl Into<String>) -> Self {
        Self::assistant_blocks(vec![ContentBlockView::Text { text: text.into() }])
    }

    /// 助手消息的块式形态（思考 + 正文 + 工具调用）
    pub fn assistant_blocks(blocks: Vec<ContentBlockView>) -> Self {
        Self::build(
            MessageRole::Assistant,
            MessageKind::new(MessageKind::CONVERSATION),
            blocks,
        )
    }

    /// 纯文字工具结果（常见路径的便捷构造，内部包成 Text 子块）
    pub fn tool_result(
        tool_use_id: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self::tool_results(vec![ContentBlockView::ToolResult {
            tool_use_id: tool_use_id.into(),
            content: vec![ContentBlockView::Text {
                text: content.into(),
            }],
            is_error,
            artifact: None,
            task_id: None,
        }])
    }

    /// 一条工具结果消息装多个结果块：一步的全部结果合并在一条里（并行批次
    /// 必须同序）、带图片、带 artifact 的都走这里，块由调用方拼
    pub fn tool_results(blocks: Vec<ContentBlockView>) -> Self {
        Self::build(
            MessageRole::User,
            MessageKind::new(MessageKind::CONVERSATION),
            blocks,
        )
    }

    /// 压缩摘要（折叠历史的替身）
    pub fn compact(text: impl Into<String>) -> Self {
        Self::build(
            MessageRole::User,
            MessageKind::new(MessageKind::COMPACT),
            vec![ContentBlockView::Text { text: text.into() }],
        )
    }

    /// 系统提示、任务通知、机器催促
    pub fn notice(text: impl Into<String>) -> Self {
        Self::build(
            MessageRole::User,
            MessageKind::new(MessageKind::NOTICE),
            vec![ContentBlockView::Text { text: text.into() }],
        )
    }

    /// 业务自己的类别：标签就是落库与出线写的那个串
    pub fn custom(label: impl Into<String>, text: impl Into<String>) -> Self {
        Self::build(
            MessageRole::User,
            MessageKind::new(label),
            vec![ContentBlockView::Text { text: text.into() }],
        )
    }

    /// 唯一内核：四个字段在这里凑齐，顺手核对角色与内容块的搭配。
    /// 不合法是调用方的 bug，debug 构建（含全部测试）当场停下，线上不为它
    /// 付运行期分支
    fn build(role: MessageRole, kind: MessageKind, content: Vec<ContentBlockView>) -> Self {
        debug_assert!(
            content.iter().all(|block| block.fits_role(role)),
            "{role:?} 不接受这些内容块: {content:?}"
        );
        Self {
            role,
            kind,
            content,
            created_at_ms: now_unix_ms(),
        }
    }

    // ─── 读 ───────────────────────────────────────────────

    pub fn role(&self) -> MessageRole {
        self.role
    }

    pub fn kind(&self) -> &MessageKind {
        &self.kind
    }

    pub fn content(&self) -> &[ContentBlockView] {
        &self.content
    }

    /// 改写块内容：丢弃过程块、截断正文、修工具调用与结果的配对都在这上面
    /// 做（历史重写不改角色，也不该把块换成另一侧才有的类型）
    pub fn content_mut(&mut self) -> &mut Vec<ContentBlockView> {
        &mut self.content
    }

    pub fn created_at_ms(&self) -> i64 {
        self.created_at_ms
    }

    /// 按原始时刻落库（重放、导入、构造历史用）：构造入口只给「现在」，
    /// 时间不参与角色与内容的纪律，所以只开放这一个字段
    pub fn with_created_at_ms(mut self, created_at_ms: i64) -> Self {
        self.created_at_ms = created_at_ms;
        self
    }

    pub fn text_content(&self) -> Option<&str> {
        self.content.iter().find_map(|b| match b {
            ContentBlockView::Text { text } => Some(text.as_str()),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{MessageKind, MessageRole, MessageView};
    use crate::wire::agent::content::ContentBlockView;

    #[test]
    fn message_keeps_custom_kind_and_timestamp() {
        let message = MessageView::notice("command finished").with_created_at_ms(1234);

        let encoded = serde_json::to_string(&message).unwrap();
        let decoded: MessageView = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.role(), MessageRole::User);
        assert!(decoded.kind().is(MessageKind::NOTICE));
        assert_eq!(decoded.created_at_ms(), 1234);
    }

    /// 业务标签原样透传：线上那一侧不认识它，但读得回来
    #[test]
    fn a_business_label_rides_the_wire_verbatim() {
        let message = MessageView::custom(MessageKind::SUB_AGENT, "干完了");
        assert_eq!(message.kind().label(), "sub_agent");
        assert!(message.kind().is_history_visible());
        assert!(!MessageKind::new(MessageKind::COMPACT).is_history_visible());
    }

    /// 序列化形状是跨进程与 TS 的约定：四个字段平铺，一个不多一个不少
    #[test]
    fn message_serializes_as_a_flat_record() {
        let encoded = serde_json::to_value(MessageView::user("hi").with_created_at_ms(7)).unwrap();
        assert_eq!(
            encoded,
            serde_json::json!({
                "role": "user",
                "kind": "conversation",
                "content": [{ "type": "text", "text": "hi" }],
                "created_at_ms": 7,
            })
        );
    }

    /// 角色与内容块的搭配在构造入口就把关：错配在 debug 构建里当场停下
    #[test]
    #[should_panic(expected = "不接受这些内容块")]
    fn assistant_rejects_a_tool_result_block() {
        let _ = MessageView::assistant_blocks(vec![ContentBlockView::ToolResult {
            tool_use_id: "t1".into(),
            content: vec![ContentBlockView::Text { text: "x".into() }],
            is_error: false,
            artifact: None,
            task_id: None,
        }]);
    }
}
