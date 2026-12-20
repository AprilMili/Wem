//! 机械压缩：把热区之前的对话压成一条压缩消息（不调模型）
//!
//! 规则只有一条：工具调用、工具输出、推理草稿全部丢弃，剩下的正文按来源
//! 打标签、依次拼成一条 compact 消息。正文记录「谈了什么、得出了什么」，
//! 工具输出与思考是过程——过程占窗口的大头，去掉它，结论还在。
//!
//! 依据：SWE-bench 上直接遮蔽工具观察，成本约为一半，解决率与 LLM 摘要相当
//! （The Complexity Trap）。压缩的范围由热区决定：热区之前的内容全部进入
//! 压缩，热区边界就是范围边界，不需要另外计算。
//!
//! 摘要尾部报一句丢弃统计（几条工具输出、多少字节、几条错误、几段推理），
//! 让模型知道「这些不在上下文里，要细节就去检索」。原文不动消息记录、也不动
//! 历史：需要时用 history_search 检索。

use crate::agent::message::MessageKind;
use wem_agent_core::model::vocabulary::ContentBlock;

use crate::agent::message::AgentMessage;

use crate::agent::context::fold::MessageFold;
use crate::agent::context::metering::usage::estimate_tokens;
use wem_agent_core::agent::estimate::estimate_text_tokens;

pub(crate) struct FoldPlan {
    /// 压缩消息的正文：保留的对话正文（带来源标签）+ 丢弃统计
    pub(crate) digest: String,
    /// 被取代的条数：消息列表前 replaced 条进入压缩，之后的是尾部
    pub(crate) replaced: usize,
    /// 计划基于的消息条数：本次压缩看到的那份列表（折叠边界的另一半）
    pub(crate) snapshot_len: usize,
    /// 丢弃的正文总字节（日志与统计用）
    pub(crate) folded_bytes: usize,
    /// 折完还剩多少（保留下来的尾部 + 这条摘要的估算）：压缩决策据此判断
    /// 「这次折叠够不够小」——计划自己说得清结果，决策方不必回头再算一遍
    pub(crate) after_tokens: u32,
}

impl FoldPlan {
    /// 折进消息视图的形状：一条检查点消息顶替前 replaced 条。边界与快照长度
    /// 都来自这份计划本身，装配阶段不必再审一遍消息列表
    pub(crate) fn into_fold(self) -> MessageFold {
        MessageFold::new(self.digest, self.replaced, self.snapshot_len)
    }
}

/// 把热区之前的对话（messages[..cutoff]）压成一条机械摘要。
///
/// 范围由 unit::hot_boundary 给出，与「机械压不压得动」无关：两种手段压的是同一
/// 段，机械算不出成品不该连范围一起没有。
///
/// 返回 None 有两种：这段没有可丢的过程（工具输出与推理都没有），或者干脆没有
/// 可压范围。前者不给机械压缩做——正文一条不删，重新打包不会变小，只会把整段
/// 前缀换一遍（下一次请求的缓存全废、消息记录多一条「取代」记录），那种历史只有摘要
/// 压得下去。
pub(crate) fn plan(
    messages: &[AgentMessage],
    cutoff: usize,
    prompt: &dyn crate::agent::sessions::prompt_text::AssemblyPrompt,
) -> Option<FoldPlan> {
    if cutoff == 0 || cutoff >= messages.len() {
        return None;
    }

    // 先统计「丢了什么」：摘要尾部要交代，模型才知道去检索而不是以为没发生
    let mut dropped_bytes = 0usize;
    let mut dropped_results = 0usize;
    let mut dropped_errors = 0usize;
    let mut dropped_reasoning = 0usize;
    for message in &messages[..cutoff] {
        for block in message.content() {
            match block {
                ContentBlock::Thinking { .. } => dropped_reasoning += 1,
                ContentBlock::ToolResult {
                    content, is_error, ..
                } => {
                    dropped_results += 1;
                    dropped_bytes += content
                        .iter()
                        .map(|sub| match sub {
                            ContentBlock::Text { text } => text.len(),
                            _ => 0,
                        })
                        .sum::<usize>();
                    if *is_error {
                        dropped_errors += 1;
                    }
                }
                _ => {}
            }
        }
    }

    // 正文一条不删、一条不截：压缩的「缩小」来自丢弃工具输出与推理草稿
    // （它们占窗口的大头），不来自对正文做取舍——正文就是「谈了什么、
    // 得出了什么」，按预算截断等于压缩时替用户挑重点，挑错了没法补救。
    // 留不下的情形由下一道闸门处理：尾部 + 摘要仍超过压缩线，就转 LLM 摘要
    let mut kept: Vec<(MessageKind, String)> = Vec::new();
    for message in &messages[..cutoff] {
        let Some(text) = prose(message) else {
            continue;
        };
        kept.push((message.kind().clone(), text.trim().to_string()));
    }
    // 尾部交代丢了什么、留了什么——措辞归 PromptText，这里只给数
    let digest = prompt.fold_digest(&crate::agent::sessions::prompt_text::FoldDigest {
        dropped_results,
        dropped_bytes,
        dropped_errors,
        dropped_reasoning,
        kept,
    });

    if dropped_results == 0 && dropped_reasoning == 0 {
        return None;
    }
    let after_tokens = estimate_text_tokens(&digest) + estimate_tokens(&messages[cutoff..]);
    Some(FoldPlan {
        digest,
        replaced: cutoff,
        snapshot_len: messages.len(),
        folded_bytes: dropped_bytes,
        after_tokens,
    })
}

/// 一条消息的「正文」：只取 Text 块（Thinking / ToolUse / ToolResult / Image
/// 都是过程或附件，不进来）；空白正文视为没有正文
fn prose(message: &AgentMessage) -> Option<String> {
    let text: String = message
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n");
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::message::MessageSender;
    use serde_json::json;

    fn tool_result(id: &str, text: &str, is_error: bool) -> AgentMessage {
        AgentMessage::tool_results(
            MessageSender::new(MessageSender::TOOL),
            vec![ContentBlock::ToolResult {
                tool_use_id: id.into(),
                content: vec![ContentBlock::Text {
                    text: text.to_string(),
                }],
                is_error,
                artifact: None,
                metadata: None,
                task_id: None,
            }],
        )
    }

    fn read_call(id: &str, path: &str) -> AgentMessage {
        AgentMessage::assistant_blocks(
            MessageSender::new(MessageSender::ASSISTANT),
            vec![ContentBlock::ToolUse {
                id: id.into(),
                name: "read_file".into(),
                input: json!({"path": path}),
            }],
        )
    }

    /// 交给文案的正文按来源种类保序：用户说的与自己说的都在，过程不进来
    #[test]
    fn fold_hands_kept_prose_to_the_prompt_in_order() {
        let messages = vec![
            AgentMessage::user("先看 a.rs"),
            AgentMessage::assistant("结论：a.rs 里是旧实现，需要替换"),
            read_call("t1", "a.rs"),
            tool_result("t1", &"x".repeat(3_000), false),
            AgentMessage::user("继续"),
        ];
        // 热区只留最后一条 → 前面四条进入压缩
        let prompt = crate::agent::sessions::prompt_text::DefaultPrompt;
        let plan = plan(&messages, 4, &prompt).expect("应产出摘要");

        assert_eq!(plan.replaced, 4);
        // 措辞归文案：按序核对「保留的正文」，工具输出不进摘要
        let user_at = plan
            .digest
            .find("先看 a.rs")
            .expect("保留的对话正文要进摘要");
        let assistant_at = plan
            .digest
            .find("结论：a.rs 里是旧实现，需要替换")
            .expect("保留的对话正文要进摘要");
        assert!(user_at < assistant_at, "保留的正文按来源顺序排列");
        assert!(!plan.digest.contains("xxxxx"), "工具输出正文不进摘要");
    }

    /// 工具输出被丢弃，丢了什么（条数、字节）交给文案——细节不在上下文，
    /// 模型该知道去检索，而不是以为没发生
    #[test]
    fn fold_counts_dropped_tool_output_for_the_prompt() {
        let messages = vec![
            read_call("t1", "a.rs"),
            tool_result("t1", &"x".repeat(3_000), false),
            AgentMessage::user("继续"),
        ];
        let prompt = crate::agent::sessions::prompt_text::DefaultPrompt;
        let plan = plan(&messages, 2, &prompt).expect("应产出摘要");
        assert!(
            plan.digest.contains("已移除 1 条工具输出（3000 字节）"),
            "丢弃统计交给文案：{}",
            plan.digest
        );
        assert!(
            plan.digest.contains("保留 0 条对话正文"),
            "工具输出正文不进摘要"
        );
    }

    /// 错误输出同样丢弃，错误条数单独交给文案——「出过错」这件事不能被抹掉
    #[test]
    fn fold_counts_error_outputs_for_the_prompt() {
        let messages = vec![
            read_call("t1", "a.rs"),
            tool_result("t1", "error: boom", true),
            AgentMessage::user("继续"),
        ];
        let prompt = crate::agent::sessions::prompt_text::DefaultPrompt;
        let plan = plan(&messages, 2, &prompt).expect("应产出摘要");
        assert!(
            plan.digest.contains("其中 1 条是错误输出"),
            "错误条数单独交给文案：{}",
            plan.digest
        );
    }

    /// 推理草稿只计数交给文案、不留正文
    #[test]
    fn fold_counts_reasoning_for_the_prompt() {
        let thinking = AgentMessage::assistant_blocks(
            MessageSender::new(MessageSender::ASSISTANT),
            vec![ContentBlock::Thinking {
                text: "我应该先读一下".into(),
                signature: None,
            }],
        );
        let messages = vec![thinking, AgentMessage::user("继续")];
        let prompt = crate::agent::sessions::prompt_text::DefaultPrompt;
        let plan = plan(&messages, 1, &prompt).expect("应产出摘要");
        assert!(
            plan.digest.contains("1 段推理草稿"),
            "推理草稿只计数交给文案：{}",
            plan.digest
        );
        assert!(
            !plan.digest.contains("我应该先读一下"),
            "推理草稿正文不进摘要"
        );
    }

    /// 没有可丢的过程就不给机械压缩做：正文一条不删，重新打包不会变小，只会把
    /// 整段前缀换一遍（缓存全废、消息记录多一条记录）。这种历史只有摘要压得下去
    #[test]
    fn plan_returns_none_when_nothing_can_be_dropped() {
        let digest =
            AgentMessage::compact(MessageSender::new(MessageSender::USER), "字".repeat(60_000));
        let messages = vec![digest, AgentMessage::user("字".repeat(10_000))];

        assert!(
            plan(
                &messages,
                1,
                &crate::agent::sessions::prompt_text::DefaultPrompt
            )
            .is_none(),
            "只有正文：机械压缩无从下手，交给摘要"
        );
    }
}
