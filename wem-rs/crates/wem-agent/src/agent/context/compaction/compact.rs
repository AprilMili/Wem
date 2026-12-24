//! 压缩 — LLM 摘要 + 压缩记录落账
//!
//! 行动前组装时预判触发：
//! 摘要作为一条 Compact 消息追加（历史永不改写，消息记录只记「取代到哪一条」），
//! 会话派生视图刷新为「摘要 + 保留尾部」。配对不变量：压缩只落在
//! tool_use↔tool_result 配对完整的边界上（组装出口的配对保证在 validate.rs，
//! 与压缩解耦）

use tokio::time::{Duration, timeout};

use crate::agent::message::AgentMessage;
use wem_agent_core::agent::runtime::{Prompt, PromptText, TaggedMessage, collect_tagged};
use wem_agent_core::model::vocabulary::{FILE_SEEN, ModelMessage};

use crate::agent::runtime::provider_input::project_message;
use wem_agent_core::agent::context::{MessageFold, limit_request_images, select_compact_split};
use wem_agent_core::model::ModelApi;

/// 摘要生成超时：LLM 网络调用可能长时间无响应，不能永久挂起——
/// 手动压缩（/compact）在调用链上 await 这个请求，挂起 = UI 永久卡住。
const COMPACT_SUMMARIZE_TIMEOUT: Duration = Duration::from_secs(120);

/// 摘要指令附带的「最近读过的文件」上限：摘要要的是「正在碰哪几个文件」，清单越长
/// 越像目录列表而不是线索；10 个够点名当前工作集，再多就是噪音
const RECENT_FILES_IN_SUMMARY: usize = 10;

/// 一次摘要请求的形状：要复用的请求前缀（system + 工具定义）与保留尾部的条数。
///
/// 缓存按 tools → system → messages 比对：少带一段，后面整段历史都按全价重算。
/// 组装现场正好手上有这两样，所以随请求一起递出去，不常驻在 ContextManager 上
#[derive(Clone)]
pub(crate) struct SummaryRequest {
    pub(crate) system: String,
    pub(crate) tools: Vec<wem_agent_core::model::ToolDef>,
    /// 保留尾部的消息条数 = 消息总数 − 被压缩的条数（范围由热区定）。
    /// 单位写进名字：这个数是消息条数，不是工作单元数
    pub(crate) keep_tail_messages: usize,
}

impl SummaryRequest {
    /// 没有共享前缀可复用的入口（手动 /compact、超窗兜底）：宁可那一次不命中
    /// 缓存，也不为此在管理器上常驻一份状态
    pub(crate) fn bare(keep_tail_messages: usize) -> Self {
        Self {
            system: String::new(),
            tools: Vec::new(),
            keep_tail_messages,
        }
    }
}

/// LLM 摘要（生成失败返回 Err 带原因；历史保持原样）
pub(crate) async fn summarize(
    messages: &[AgentMessage],
    request: &SummaryRequest,
    api: &dyn ModelApi,
    prompt: &dyn Prompt,
) -> Result<MessageFold, String> {
    let Some((old_messages, retained_tail)) =
        select_compact_split(messages, request.keep_tail_messages)
    else {
        return Err("工作单元太少，无需压缩".to_string());
    };

    // 摘要请求 = 真实请求的前缀 + 末尾一条指令：工具、system、历史都与正常请求
    // 逐字节一致，缓存才命中（否则整份历史按全价重算）。这条指令是唯一的新输入
    let mut instruction = prompt.text(PromptText::SummaryRequest);
    // 摘要不等于看过：只把最近读过的路径点给下一手，摘要消息本身不贴 file.seen
    let files = recent_files(old_messages);
    if !files.is_empty() {
        instruction.push_str("\n\n");
        instruction.push_str(&prompt.text(PromptText::SummaryRecentFiles { files: &files }));
    }

    // 摘要请求与真实请求走同一道每请求图片总量闸：先改自己这份前缀副本，
    // 存储的历史不动
    let mut request_prefix = old_messages.to_vec();
    limit_request_images(
        &mut request_prefix,
        &super::super::assembly::pipeline::image_file_bytes,
        prompt,
    );
    let mut prefix: Vec<ModelMessage> = request_prefix.iter().map(project_message).collect();
    prefix.push(ModelMessage::user(instruction));
    let summary = timeout(
        COMPACT_SUMMARIZE_TIMEOUT,
        api.complete_generation(&request.system, &prefix, &request.tools),
    )
    .await
    .map_err(|_| format!("摘要生成超时（{}s）", COMPACT_SUMMARIZE_TIMEOUT.as_secs()))?
    .map_err(|e| format!("摘要生成失败: {e}"))?;
    // 自检：摘要仍是模型的二次生成物，仍可能把调用当成正文写出来。
    // 不改写——静默改写会让「摘要说了什么」与消息记录记了什么脱节，
    // 留一条可追踪的告警，让这类残渣下次出现时能被看见
    if let Some(marker) = pseudo_call_marker(&summary) {
        tracing::warn!(
            marker,
            summary_chars = summary.chars().count(),
            "压缩摘要里出现伪工具调用标记（保留原文）"
        );
    }
    // 被取代的条数 = 快照里进入摘要的那一段；尾部原样留在视图里，不复制内容
    Ok(MessageFold::new(
        prompt.text(PromptText::EarlierSummary { summary: &summary }),
        messages.len() - retained_tail.len(),
        messages.len(),
    ))
}

/// 进入摘要的那一段里最近读过的文件（去重，最近读过的在后，只留最后几个）。
/// 只认 file.seen：产物续读的 artifact.seen 是落盘产物，不是工作碰过的文件
fn recent_files(messages: &[AgentMessage]) -> Vec<String> {
    let mut files: Vec<String> = Vec::new();
    for TaggedMessage { tags, .. } in collect_tagged(messages, Some(FILE_SEEN), None) {
        for tag in tags {
            if !files.contains(&tag.key) {
                files.push(tag.key);
            }
        }
    }
    let dropped = files.len().saturating_sub(RECENT_FILES_IN_SUMMARY);
    files.split_off(dropped)
}

// ─── 摘要产物自检 ──────────────────────────────────────────────

/// 摘要里不该出现的伪工具调用标记。
///
/// 依据：历史 6 条压缩摘要里有 5 条把模型写在草稿里的调用搬了进来
/// （<｜｜DSML｜｜invoke name="read_file">、<parameter name=…> 这类）。残渣
/// 一旦进了上下文，就变成下一个模型眼里的「真实调用记录」。这里只负责发现，
/// 不改写摘要——改写会让摘要与消息记录脱节
const PSEUDO_CALL_MARKERS: &[&str] = &[
    "｜｜DSML｜｜",
    "<parameter",
    "<invoke",
    "</invoke",
    "<antml:",
    "<function_call",
];

/// 命中第一个伪调用标记（无命中返回 None）
fn pseudo_call_marker(text: &str) -> Option<&'static str> {
    PSEUDO_CALL_MARKERS
        .iter()
        .copied()
        .find(|marker| text.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::message::MessageKind;
    use serde_json::json;
    use wem_agent_core::model::vocabulary::{ARTIFACT_SEEN, ContentBlock, Tag};

    /// 一条带标签的工具结果消息：标签挂在结果块上（call 是它回应的那次调用）
    fn seen_message(call: &str, tags: Vec<Tag>) -> AgentMessage {
        AgentMessage::tool_results(vec![ContentBlock::ToolResult {
            tool_use_id: call.into(),
            content: vec![ContentBlock::Text {
                text: format!("{call} 的输出"),
            }],
            is_error: false,
            artifact: None,
            task_id: None,
            tags,
        }])
    }

    /// 摘要附带的最近文件：只认 file.seen、去重、只留进入摘要的那一段
    #[test]
    fn recent_files_keeps_file_seen_keys_of_the_range_only() {
        let seen = |kind: &str, key: &str| Tag::new(kind, key, serde_json::json!({}));
        let messages = vec![
            seen_message("t1", vec![seen(FILE_SEEN, "a.rs")]),
            seen_message("t2", vec![seen(FILE_SEEN, "a.rs"), seen(FILE_SEEN, "b.rs")]),
            seen_message("t3", vec![seen(ARTIFACT_SEEN, "spilled.log")]),
            AgentMessage::user("没标签"),
        ];
        assert_eq!(recent_files(&messages), ["a.rs", "b.rs"]);
        assert!(recent_files(&[]).is_empty());
        // 超过上限只留最近读过的那几个
        let many: Vec<AgentMessage> = (0..15)
            .map(|index| seen_message("t1", vec![seen(FILE_SEEN, &format!("f{index}.rs"))]))
            .collect();
        assert_eq!(recent_files(&many).len(), RECENT_FILES_IN_SUMMARY);
        assert_eq!(recent_files(&many)[0], "f5.rs", "前面的被截掉，留最近的");
    }

    /// 摘要输入必须包含工具调用与结果：「做过什么」的事实几乎都在工具轮里，
    /// 摘要产物里若仍残留伪调用标记，要被发现（只告警、不改写）
    #[test]
    fn pseudo_call_marker_flags_leaked_markup() {
        assert_eq!(
            pseudo_call_marker("做了什么 <｜｜DSML｜｜invoke name=\"read_file\"> 等等"),
            Some("｜｜DSML｜｜")
        );
        assert_eq!(
            pseudo_call_marker("a <parameter name=\"path\">x</parameter>"),
            Some("<parameter")
        );
        assert_eq!(
            pseudo_call_marker("## Goal\n- 修掉 a.rs 的报错\n## Progress\n- [x] 已改"),
            None,
            "干净摘要不该误报"
        );
    }

    /// 摘要请求的形状：system 原样、范围是热区之前的那一段、末尾一条指令；尾部不进摘要
    #[tokio::test]
    async fn summary_request_carries_prefix_and_range() {
        struct Capturing(std::sync::Mutex<Vec<(String, Vec<ModelMessage>)>>);

        #[async_trait::async_trait]
        impl ModelApi for Capturing {
            async fn stream_generation(
                &self,
                _system: &str,
                _messages: &[ModelMessage],
                _tools: &[wem_agent_core::model::ToolDef],
            ) -> Result<wem_agent_core::model::GenerationStream, wem_agent_core::model::ModelApiError>
            {
                unreachable!("压缩不走流式生成");
            }

            async fn complete_generation(
                &self,
                system: &str,
                messages: &[ModelMessage],
                _tools: &[wem_agent_core::model::ToolDef],
            ) -> Result<String, wem_agent_core::model::ModelApiError> {
                self.0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((system.to_string(), messages.to_vec()));
                Ok("摘要".into())
            }
        }

        let api = Capturing(std::sync::Mutex::new(Vec::new()));
        let mut cm = crate::agent::context::manager::ContextState::new(
            crate::agent::runtime::ContextManagerInit {
                initial_context: Vec::new(),
                scope_cancel: tokio_util::sync::CancellationToken::new(),
            },
            std::sync::Arc::new(crate::agent::prompt::DefaultPrompt),
            std::sync::Arc::new(crate::tests::TestProbe),
            std::sync::Arc::new(wem_agent_core::agent::runtime::InMemoryRecorder::default()),
            crate::agent::runtime::ContextManagerConfig::default(),
        );
        let tool_use = |call: &str| {
            AgentMessage::assistant_blocks(vec![ContentBlock::ToolUse {
                id: call.into(),
                name: "read_file".into(),
                input: json!({ "path": "a.rs" }),
            }])
        };
        cm.set_messages(vec![
            AgentMessage::user("问题：改 a.rs"),
            tool_use("t1"),
            seen_message(
                "t1",
                vec![
                    Tag::new(FILE_SEEN, "a.rs", serde_json::json!({ "version": "v1" })),
                    Tag::new(ARTIFACT_SEEN, "spilled.log", serde_json::json!({})),
                ],
            ),
            // 尾部是一整轮工具往返：调用与结果同进同出
            tool_use("t2"),
            seen_message(
                "t2",
                vec![Tag::new(FILE_SEEN, "tail.rs", serde_json::json!({}))],
            ),
        ]);
        let fold = summarize(
            cm.messages(),
            &SummaryRequest {
                system: "SYS".into(),
                tools: Vec::new(),
                keep_tail_messages: 2,
            },
            &api,
            cm.prompt().as_ref(),
        )
        .await
        .expect("摘要成功");
        assert!(
            cm.apply_compact(fold, crate::agent::runtime::CompactionReason::OverLine)
                .await
                .expect("落账成功"),
            "没有并发写入时快照不过期"
        );

        let seen = api.0.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(seen.len(), 1, "一次压缩一次摘要调用");
        let (system, messages) = &seen[0];
        assert_eq!(system, "SYS", "system 原样传给摘要模型");
        assert_eq!(messages.len(), 4, "范围三条 + 末尾一条指令");
        assert_eq!(
            messages[3].role,
            wem_agent_core::model::vocabulary::Role::User,
            "指令是一条 user 消息"
        );
        let texts: Vec<String> = messages
            .iter()
            .map(|message| {
                message
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect();
        assert!(texts[0].contains("问题：改 a.rs"), "范围从第一条开始");
        assert!(
            texts.iter().all(|text| !text.contains("t2 的输出")),
            "尾部不进摘要"
        );
        assert!(
            texts[3].contains("a.rs")
                && !texts[3].contains("spilled.log")
                && !texts[3].contains("tail.rs"),
            "指令附带进入摘要那一段里最近读过的文件（只认 file.seen）: {}",
            texts[3]
        );
        drop(seen);
        assert_eq!(cm.messages().len(), 3, "摘要 + 保留的尾部两条");
        assert_eq!(cm.messages()[0].kind(), &MessageKind::Compact);
        assert!(
            collect_tagged(&cm.messages()[..1], None, None).is_empty(),
            "摘要不等于看过：摘要消息不贴 file.seen"
        );
    }

    /// 摘要前缀也守每请求图片总量闸：21 张旧图只保留最新 20 张，最旧的换成占位
    #[tokio::test]
    async fn summary_prefix_applies_the_same_image_budget() {
        struct Capturing(std::sync::Mutex<Vec<ModelMessage>>);

        #[async_trait::async_trait]
        impl ModelApi for Capturing {
            async fn stream_generation(
                &self,
                _system: &str,
                _messages: &[ModelMessage],
                _tools: &[wem_agent_core::model::ToolDef],
            ) -> Result<wem_agent_core::model::GenerationStream, wem_agent_core::model::ModelApiError>
            {
                unreachable!("压缩不走流式生成");
            }

            async fn complete_generation(
                &self,
                _system: &str,
                messages: &[ModelMessage],
                _tools: &[wem_agent_core::model::ToolDef],
            ) -> Result<String, wem_agent_core::model::ModelApiError> {
                self.0
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .extend(messages.iter().cloned());
                Ok("摘要".into())
            }
        }

        let api = Capturing(std::sync::Mutex::new(Vec::new()));
        let messages: Vec<AgentMessage> = (0..21)
            .map(|index| {
                AgentMessage::user_blocks(vec![ContentBlock::Image {
                    path: format!("/missing/shot-{index}.png"),
                    width: Some(10),
                    height: Some(10),
                }])
            })
            .collect();
        let _fold = summarize(
            &messages,
            &SummaryRequest::bare(0),
            &api,
            &crate::agent::prompt::DefaultPrompt,
        )
        .await
        .expect("摘要成功");

        assert_eq!(messages.len(), 21);
        assert!(
            matches!(messages[0].content()[0], ContentBlock::Image { .. }),
            "摘要改的是自己的前缀副本，传入的历史不变"
        );
        let captured = api.0.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(captured.len(), 22, "21 条前缀 + 1 条摘要指令");
        assert_eq!(
            captured[0].content,
            vec![ContentBlock::Text {
                text: "[image omitted: too many images in this request]".into()
            }],
            "最旧的图片在前缀里换成占位"
        );
        assert!(matches!(captured[1].content[0], ContentBlock::Image { .. }));
        assert!(matches!(
            captured[20].content[0],
            ContentBlock::Image { .. }
        ));
    }
}
