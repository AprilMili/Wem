//! 消息的投影：内核的消息记录与内容块 → 线上的 MessageView 与 ContentBlockView。
//!
//! 消息在三处出线：历史页、上下文快照、名册与队列。块逐种穷尽 match：
//! 内核加一种块，这里先编译不过。角色照消息自己的角色，类别照内核的标签——
//! 两个档位的词是同一套，出线不改写。

use wem_agent::agent::message::AgentMessage;
use wem_agent_core::model::vocabulary::Role;

use wem_protocol::{ContentBlockView, MessageKind, MessageView, ToolArtifactRefView};

// ─── 消息 ───────────────────────────────────────────────────────

/// 一条消息记录 → 线上消息。块级入口原样带走块，文本类（压缩摘要、提示、业务
/// 标签）按各自的入口拼正文，角色与内容块的搭配仍由接口对象把关。
/// 块上的标签不出线：界面要显示 agent 读过哪些文件时再投影
pub(crate) fn message_view(message: &AgentMessage) -> MessageView {
    let blocks: Vec<ContentBlockView> = message.content().iter().filter_map(block_view).collect();
    match message.kind() {
        wem_agent::agent::message::MessageKind::Conversation => {
            // 消息只有用户与助手两种角色（内核的构造入口定死）；不是助手的按用户
            // 侧还原，别让一行来历不明的数据掀翻投影
            if message.role() == Role::Assistant {
                MessageView::assistant_blocks(blocks)
            } else {
                MessageView::user_blocks(blocks)
            }
        }
        wem_agent::agent::message::MessageKind::Compact => MessageView::compact(text_of(&blocks)),
        wem_agent::agent::message::MessageKind::Notice => MessageView::notice(text_of(&blocks)),
        wem_agent::agent::message::MessageKind::Custom(label) => {
            MessageView::custom(label.as_ref(), text_of(&blocks))
        }
    }
}

/// 类别级投影：内核的种类带的就是出线那个串（两边同一套词），上下文统计的
/// 类别轴走这里
pub(crate) fn kind_view(kind: &wem_agent::agent::message::MessageKind) -> MessageKind {
    MessageKind::new(kind.label())
}

/// 块级投影：工具变化块只服务模型投影（additional_tools），不出线——出线保留
/// 同消息的 Text 正文即可。工具结果里的子块与 artifact 引用递归翻，块上的标签不出线
fn block_view(block: &wem_agent_core::model::vocabulary::ContentBlock) -> Option<ContentBlockView> {
    Some(match block {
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
            tags: _,
        } => ContentBlockView::ToolResult {
            tool_use_id: tool_use_id.clone(),
            content: content.iter().filter_map(block_view).collect(),
            is_error: *is_error,
            artifact: artifact.as_ref().map(artifact_view),
            task_id: task_id.clone(),
        },
        wem_agent_core::model::vocabulary::ContentBlock::Image { path, .. } => {
            ContentBlockView::Image { path: path.clone() }
        }
        wem_agent_core::model::vocabulary::ContentBlock::ToolChange { .. } => return None,
    })
}

/// 落盘产物的引用 → 线上引用（消息里的工具结果与上下文报告的分段共用）
pub(crate) fn artifact_view(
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
    use wem_agent::agent::message::AgentMessage;
    use wem_agent_core::model::ToolDef;
    use wem_agent_core::model::vocabulary::{ContentBlock, Tag, ToolArtifactRef};

    /// 五种块、四种类别各自翻成线上形状：断言的是整条 JSON（字段名与结构），
    /// 哪天真把线上字段改了，这条先红。块上的标签不出线
    #[test]
    fn message_view_carries_every_block_and_kind_to_the_wire() {
        let cases = vec![
            (
                AgentMessage::user_blocks(vec![
                    ContentBlock::Text {
                        text: "看图".into(),
                    },
                    ContentBlock::Image {
                        path: "uploads/a.png".into(),
                        width: None,
                        height: None,
                    },
                ]),
                json!({
                    "role": "user",
                    "kind": "conversation",
                    "content": [
                        { "type": "text", "text": "看图" },
                        { "type": "image", "path": "uploads/a.png" },
                    ],
                }),
            ),
            (
                AgentMessage::assistant_blocks(vec![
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
                ]),
                json!({
                    "role": "assistant",
                    "kind": "conversation",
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
                AgentMessage::tool_results(vec![ContentBlock::ToolResult {
                    tool_use_id: "call-1".into(),
                    content: vec![ContentBlock::Text { text: "ok".into() }],
                    is_error: false,
                    artifact: Some(ToolArtifactRef {
                        path: "out.log".into(),
                        original_bytes: 9,
                    }),
                    task_id: Some("task-9".into()),
                    tags: vec![Tag::new(
                        "file.seen",
                        "l:/work/a.rs",
                        json!({ "version": "v1" }),
                    )],
                }]),
                json!({
                    "role": "user",
                    "kind": "conversation",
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
                AgentMessage::compact("摘要"),
                json!({
                    "role": "user",
                    "kind": "compact",
                    "content": [{ "type": "text", "text": "摘要" }],
                }),
            ),
            (
                AgentMessage::custom(wem_agent::agent::message_label::SUB_AGENT_REPORT, "干完了"),
                json!({
                    "role": "user",
                    "kind": "sub_agent",
                    "content": [{ "type": "text", "text": "干完了" }],
                }),
            ),
            (
                AgentMessage::notice("命令结束"),
                json!({
                    "role": "user",
                    "kind": "notice",
                    "content": [{ "type": "text", "text": "命令结束" }],
                }),
            ),
            (
                AgentMessage::tool_change(
                    vec![ToolDef {
                        name: "grep".into(),
                        description: "搜".into(),
                        input_schema: json!({ "type": "object" }),
                    }],
                    Vec::new(),
                    "工具变化",
                ),
                json!({
                    "role": "user",
                    "kind": "notice",
                    "content": [{ "type": "text", "text": "工具变化" }],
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
