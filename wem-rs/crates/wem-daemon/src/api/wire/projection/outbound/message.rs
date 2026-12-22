//! 消息的投影：内核的消息记录与内容块 → 线上的 MessageView 与 ContentBlockView。
//!
//! 消息在三处出线：历史页、上下文快照、名册与队列。块与种类各自穷尽 match：
//! 内核加一种块或一档种类，这里先编译不过。

use wem_agent::agent::message::AgentMessage;
use wem_agent::agent::message_label;

use wem_protocol::{
    ContentBlockView, MessageKind, MessageSenderView, MessageView, ToolArtifactRefView,
};

// ─── 消息 ───────────────────────────────────────────────────────

/// 一条消息记录 → 线上消息。种类在两边各有一份，这里用内核那一份做 match，
/// 每一档走线上那一档自己的构造入口：种类与内容块的搭配仍由接口对象把关。
pub(crate) fn message_view(message: &AgentMessage) -> MessageView {
    // 三个部件一次取齐（内核那边是穷尽解构：消息记录里加字段时那边先编译不过）
    let (sender, kind, content) = message.parts();
    let sender = sender_view(sender);
    let blocks = content.iter().map(block_view).collect::<Vec<_>>();
    match kind {
        // 块式入口：正文与附件图片、思考与工具调用原样带走
        wem_agent::agent::message::MessageKind::User => MessageView::user_blocks(sender, blocks),
        wem_agent::agent::message::MessageKind::Assistant => {
            MessageView::assistant_blocks(sender, blocks)
        }
        wem_agent::agent::message::MessageKind::ToolResult => {
            MessageView::tool_results(sender, blocks)
        }
        // 文本类：这几档只装正文（消息记录一侧的构造纪律已核），正文拼回一段。环境与
        // hook 的发送者在接口对象里是固定的一份，照它自己的入口定
        wem_agent::agent::message::MessageKind::Environment => {
            MessageView::environment(text_of(&blocks))
        }
        wem_agent::agent::message::MessageKind::Compact => {
            MessageView::compact(sender, text_of(&blocks))
        }
        wem_agent::agent::message::MessageKind::Notice => {
            MessageView::notice(sender, text_of(&blocks))
        }
        // 业务自己的种类：查表出线，线上仍是产品的那几档；不认识的落 notice 并留痕
        wem_agent::agent::message::MessageKind::Custom(label) => match business_kind_view(label) {
            MessageKind::SubAgent => MessageView::sub_agent(sender, text_of(&blocks)),
            _ => MessageView::notice(sender, text_of(&blocks)),
        },
    }
}

fn sender_view(sender: &wem_agent::agent::message::MessageSender) -> MessageSenderView {
    MessageSenderView::new(sender.as_str())
}

/// 种类级投影：八档一一对应。消息本体按档分支构造（见 message_view），
/// 分类统计与用量事件的分账走这里
pub(crate) fn kind_view(kind: &wem_agent::agent::message::MessageKind) -> MessageKind {
    match kind {
        wem_agent::agent::message::MessageKind::User => MessageKind::User,
        wem_agent::agent::message::MessageKind::Assistant => MessageKind::Assistant,
        wem_agent::agent::message::MessageKind::ToolResult => MessageKind::ToolResult,
        wem_agent::agent::message::MessageKind::Environment => MessageKind::Environment,
        wem_agent::agent::message::MessageKind::Compact => MessageKind::Compact,
        wem_agent::agent::message::MessageKind::Notice => MessageKind::Notice,
        wem_agent::agent::message::MessageKind::Custom(label) => business_kind_view(label),
    }
}

/// 业务自己的消息记录标签 → 线上那一档。查表覆盖业务现有的全部标签；不认识的
/// 落 notice（线上没有「未知」档，取最接近的机器消息）并留一条 warn
fn business_kind_view(label: &str) -> MessageKind {
    match label {
        message_label::SUB_AGENT_REPORT => MessageKind::SubAgent,
        other => {
            tracing::warn!(kind = other, "未知的业务消息种类，出线按 notice 投影");
            MessageKind::Notice
        }
    }
}

/// 块级投影：五种块一一对应。工具结果里的子块与 artifact 引用递归翻。
fn block_view(block: &wem_agent_core::model::vocabulary::ContentBlock) -> ContentBlockView {
    match block {
        wem_agent_core::model::vocabulary::ContentBlock::Text { text } => {
            ContentBlockView::Text { text: text.clone() }
        }
        wem_agent_core::model::vocabulary::ContentBlock::Thinking { text, signature } => {
            ContentBlockView::Thinking {
                text: text.clone(),
                signature: signature.clone(),
            }
        }
        wem_agent_core::model::vocabulary::ContentBlock::ToolUse { id, name, input } => {
            ContentBlockView::ToolUse {
                id: id.clone(),
                name: name.clone(),
                input: input.clone(),
            }
        }
        wem_agent_core::model::vocabulary::ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
            artifact,
            task_id,
        } => ContentBlockView::ToolResult {
            tool_use_id: tool_use_id.clone(),
            content: content.iter().map(block_view).collect(),
            is_error: *is_error,
            artifact: artifact.as_ref().map(artifact_view),
            task_id: task_id.clone(),
        },
        wem_agent_core::model::vocabulary::ContentBlock::Image { path } => {
            ContentBlockView::Image { path: path.clone() }
        }
    }
}

fn artifact_view(
    artifact: &wem_agent_core::model::vocabulary::ToolArtifactRef,
) -> ToolArtifactRefView {
    let wem_agent_core::model::vocabulary::ToolArtifactRef {
        path,
        original_bytes,
    } = artifact;
    ToolArtifactRefView {
        path: path.clone(),
        original_bytes: *original_bytes,
    }
}

/// 文本类消息的正文：这几档只装正文块（消息记录一侧的构造纪律已核），多个正文块拼成
/// 一段。真碰上非正文块（老消息记录里的坏行）就留痕跳过——不为一行坏数据丢掉整条
/// 消息，也不静默把内容吞掉
fn text_of(blocks: &[ContentBlockView]) -> String {
    let mut text = String::new();
    for block in blocks {
        match block {
            ContentBlockView::Text { text: part } => text.push_str(part),
            other => tracing::warn!(block = ?other, "文本类消息里出现非正文块，已跳过"),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wem_agent::agent::message::{AgentMessage, MessageSender};
    use wem_agent_core::model::vocabulary::{ContentBlock, ToolArtifactRef};

    /// 五种块、八种种类各自翻成线上形状：断言的是整条 JSON（字段名与结构），
    /// 哪天真把线上字段改了，这条先红
    #[test]
    fn message_view_carries_every_block_and_kind_to_the_wire() {
        let cases = vec![
            (
                AgentMessage::user_blocks(
                    MessageSender::agent("main"),
                    vec![
                        ContentBlock::Text {
                            text: "看图".into(),
                        },
                        ContentBlock::Image {
                            path: "uploads/a.png".into(),
                        },
                    ],
                ),
                json!({
                    "sender": "agent:main",
                    "kind": "user",
                    "content": [
                        { "type": "text", "text": "看图" },
                        { "type": "image", "path": "uploads/a.png" },
                    ],
                }),
            ),
            (
                AgentMessage::assistant_blocks(
                    MessageSender::new(MessageSender::ASSISTANT),
                    vec![
                        ContentBlock::Thinking {
                            text: "先读文件".into(),
                            signature: Some("sig".into()),
                        },
                        ContentBlock::Text {
                            text: "读一下".into(),
                        },
                        ContentBlock::ToolUse {
                            id: "call-1".into(),
                            name: "read_file".into(),
                            input: json!({ "path": "a.rs" }),
                        },
                    ],
                ),
                json!({
                    "sender": "assistant",
                    "kind": "assistant",
                    "content": [
                        { "type": "thinking", "text": "先读文件", "signature": "sig" },
                        { "type": "text", "text": "读一下" },
                        {
                            "type": "tool_use",
                            "id": "call-1",
                            "name": "read_file",
                            "input": { "path": "a.rs" },
                        },
                    ],
                }),
            ),
            (
                AgentMessage::tool_results(
                    MessageSender::tool("shell"),
                    vec![ContentBlock::ToolResult {
                        tool_use_id: "call-1".into(),
                        content: vec![ContentBlock::Text { text: "ok".into() }],
                        is_error: false,
                        artifact: Some(ToolArtifactRef {
                            path: "out.log".into(),
                            original_bytes: 9,
                        }),
                        task_id: Some("task-9".into()),
                    }],
                ),
                json!({
                    "sender": "tool:shell",
                    "kind": "tool_result",
                    "content": [{
                        "type": "tool_result",
                        "tool_use_id": "call-1",
                        "content": [{ "type": "text", "text": "ok" }],
                        "is_error": false,
                        "artifact": { "path": "out.log", "original_bytes": 9 },
                        "task_id": "task-9",
                    }],
                }),
            ),
            (
                AgentMessage::environment("cwd 变了"),
                json!({
                    "sender": "environment",
                    "kind": "environment",
                    "content": [{ "type": "text", "text": "cwd 变了" }],
                }),
            ),
            (
                AgentMessage::compact(MessageSender::new(MessageSender::SYSTEM), "摘要"),
                json!({
                    "sender": "system",
                    "kind": "compact",
                    "content": [{ "type": "text", "text": "摘要" }],
                }),
            ),
            (
                AgentMessage::custom(
                    MessageSender::agent("sub-1"),
                    wem_agent::agent::message_label::SUB_AGENT_REPORT,
                    "干完了",
                ),
                json!({
                    "sender": "agent:sub-1",
                    "kind": "sub_agent",
                    "content": [{ "type": "text", "text": "干完了" }],
                }),
            ),
            (
                AgentMessage::notice(MessageSender::source("shell"), "命令结束"),
                json!({
                    "sender": "source:shell",
                    "kind": "notice",
                    "content": [{ "type": "text", "text": "命令结束" }],
                }),
            ),
        ];

        for (message, expected) in cases {
            let mut value = serde_json::to_value(super::message_view(&message)).expect("可序列化");
            // 时间戳是出线那一刻的钟：先确认它确实出线（字段名固定），值不比
            let created_at = value
                .as_object_mut()
                .expect("线上消息是个对象")
                .remove("created_at_ms")
                .expect("线上消息必须带时间戳");
            assert!(
                created_at.as_i64().is_some_and(|ms| ms > 0),
                "时间戳应为毫秒整数: {created_at}"
            );
            assert_eq!(value, expected, "投影结果与线上形状不一致: {message:?}");
        }
    }
}
