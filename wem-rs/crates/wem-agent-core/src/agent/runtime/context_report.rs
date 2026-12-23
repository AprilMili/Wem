//! ContextReport — 账对外的唯一读模型：这一步的上下文占了多少、由哪些段组成、
//! 压缩过什么、有什么警告、有效消息里带着哪些标签。三类读者各取所需：工具经
//! ToolContext 的快照取 facts、监控取分段与用量、压缩取用量与分段和 facts。
//!
//! 占用的总量与分类从计量来（与 UsageSamples 同一个出口，校准后的数）；分段按
//! 请求顺序走一遍组装产物，各段的 token 是本地估算——同一把估算尺子，不经校准。
//! 文案不在这里：警告与原因的字句由产品（PromptText 的实现）给，内核只记事实。

use crate::agent::context::estimate_tokens;
use crate::agent::estimate::estimate_text_tokens;
use crate::agent::message::MessageKind;
use crate::agent::runtime::context_entry::ContextEntry;
use crate::agent::runtime::context_manager::{TaggedMessage, message_tags};
use crate::agent::runtime::context_usage::{CompactStatus, UsageSample, UsageSamples};
use crate::agent::runtime::model_context::ModelContext;
use crate::model::vocabulary::{ContentBlock, ToolArtifactRef};

/// 一步上下文的报告
#[derive(Debug, Clone, PartialEq)]
pub struct ContextReport {
    /// 对应哪一步（与 StepProgress 同一个数）；None = 预览，不对应任何一步
    pub step: Option<u64>,
    /// 这一步的硬上限（模型窗口与角色额度取小）
    pub budget_tokens: u32,
    pub used: UsedTokens,
    /// 后台压缩此刻的状态：有没有摘要在跑、有没有待应用的结果
    pub compact: CompactStatus,
    /// 最近几次 provider 上报的采样（新的在后；预览不追加样本）
    pub recent_usage: Vec<UsageSample>,
    /// 按请求顺序：system、工具声明，然后是条目里的环境项、摘要与消息
    pub segments: Vec<Segment>,
    pub history: CompactionHistory,
    /// 压不动、推迟的可选来源、环境块截断这一类事实的字句（文案归产品）
    pub warnings: Vec<String>,
    /// 有效消息里带着的全部标签（构造报告时扫一次，按消息顺序）。摘要器据此
    /// 带上「最近读过的文件」；它是账上事实的只读投影，不另成一份真相
    pub facts: Vec<TaggedMessage>,
}

/// 占用的分类。total 是唯一的那个数（与 UsageSamples.used 同源，校准后的值）；
/// 五个分类是本地估算的分账，没校准时加起来就是 total
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsedTokens {
    pub total: u32,
    pub system: u32,
    /// 环境项（基线与尾部更新）
    pub environment: u32,
    /// 工具声明
    pub tools: u32,
    /// 压缩摘要那条消息
    pub summary: u32,
    /// 摘要之外的对话消息
    pub messages: u32,
}

impl UsedTokens {
    /// 从计量快照取：分类按快照的分账拆，Compact 那一项是摘要
    pub fn of(usage: &UsageSamples) -> Self {
        let summary = usage
            .by_kind
            .iter()
            .find(|(kind, _)| *kind == MessageKind::Compact)
            .map_or(0, |(_, tokens)| *tokens);
        Self {
            total: usage.used,
            system: usage.system_tokens,
            environment: usage.runtime_tokens,
            tools: usage.tools_tokens,
            summary,
            messages: usage.messages_tokens.saturating_sub(summary),
        }
    }
}

/// 请求里的一段
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Segment {
    /// system 字段：来源是默认模板还是客户端覆盖
    System { source: SystemSource, tokens: u32 },
    /// 工具声明：进了声明面的来源、条数，超过 schema 预算被推迟的可选来源，
    /// 与声明总量是否越过预算（越过时可选来源一律推迟）
    Tools {
        sources: Vec<String>,
        count: usize,
        tokens: u32,
        deferred_sources: Vec<String>,
        over_budget: bool,
    },
    /// 环境项：首次基线或尾部更新
    Environment { initial: bool, tokens: u32 },
    /// 压缩摘要那条消息。覆盖的条数不知道时（重放带来的摘要）是 None
    Summary {
        tokens: u32,
        covered_messages: Option<usize>,
    },
    /// 连续的一段对话消息：start 是本请求消息序列里的起点。
    /// artifacts 是其中落盘产物的引用与引用本身的 token（已计入 tokens）
    Messages {
        start: usize,
        count: usize,
        tokens: u32,
        artifacts: Vec<(ToolArtifactRef, u32)>,
    },
}

/// system 的来源
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SystemSource {
    Default,
    Override,
}

/// 这个进程内记下的压缩历史。重启不回填：日志重放只恢复视图，计数从出生重新记
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CompactionHistory {
    /// 被摘要顶替的消息条数
    pub folded_messages: usize,
    /// 摘要次数（机械折叠与调模型都算）
    pub summaries: usize,
    pub last: Option<CompactionReason>,
}

/// 上一次压缩为什么发生
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionReason {
    /// 越过压缩线（后台或同步）
    OverLine,
    /// 超窗恢复：模型接口报告超长后就地压缩
    Overflow,
    /// 手动 /compact
    Manual,
}

/// 拼一份报告要的事实。用量与组装产物是量的那两样；其余是账本与这一步的配置，
/// 由管理器给
pub struct ReportInput<'a> {
    pub step: Option<u64>,
    /// 这一步的用量快照（预算、分账、压缩状态、采样都从它取）
    pub usage: &'a UsageSamples,
    pub context: &'a ModelContext,
    pub system_source: SystemSource,
    pub history: CompactionHistory,
    /// 视图里那条摘要顶替的条数（视图里没有摘要、或重放带来的摘要不知道时为 None）
    pub summary_covered: Option<usize>,
    pub warnings: Vec<String>,
}

impl ContextReport {
    /// 按组装产物走一遍，拼一份报告。用量从计量快照取（占用只有那一个来源）
    pub fn describe(input: ReportInput<'_>) -> Self {
        let ReportInput {
            step,
            usage,
            context,
            system_source,
            history,
            summary_covered,
            warnings,
        } = input;
        let mut sources: Vec<String> = context.tool_set.source_ids().into_iter().collect();
        sources.sort();
        // 越线按表自带的预算判：解析时已按它裁过可选来源，还越线的只剩核心工具
        // 自己就超了预算——预算随表走，报告不另收一个数
        let schema_budget = context.tool_set.schema_budget_tokens();
        let mut segments = vec![
            Segment::System {
                source: system_source,
                tokens: usage.system_tokens,
            },
            Segment::Tools {
                sources,
                count: context.tool_set.defs().len(),
                tokens: usage.tools_tokens,
                deferred_sources: context.tool_set.deferred_source_ids().to_vec(),
                over_budget: schema_budget != 0 && usage.tools_tokens > schema_budget,
            },
        ];
        // 连续的对话消息并成一段；摘要与环境项各自成段，按请求顺序落位
        let mut open: Option<(usize, usize, u32, Vec<(ToolArtifactRef, u32)>)> = None;
        let mut message_index = 0usize;
        let mut facts = Vec::new();
        for entry in &context.entries {
            match entry {
                ContextEntry::Runtime { initial, content } => {
                    flush_messages(&mut open, &mut segments);
                    segments.push(Segment::Environment {
                        initial: *initial,
                        tokens: estimate_text_tokens(content),
                    });
                }
                ContextEntry::Message(message) => {
                    let tokens = estimate_tokens(std::slice::from_ref(message));
                    let tags: Vec<_> = message_tags(message).cloned().collect();
                    if !tags.is_empty() {
                        facts.push(TaggedMessage {
                            seq: message_index as u64,
                            tags,
                        });
                    }
                    if message.kind() == &MessageKind::Compact {
                        flush_messages(&mut open, &mut segments);
                        segments.push(Segment::Summary {
                            tokens,
                            covered_messages: summary_covered,
                        });
                    } else {
                        let slot = open.get_or_insert_with(|| (message_index, 0, 0, Vec::new()));
                        slot.1 += 1;
                        slot.2 += tokens;
                        slot.3.extend(artifact_mentions(message));
                    }
                    message_index += 1;
                }
            }
        }
        flush_messages(&mut open, &mut segments);
        Self {
            step,
            budget_tokens: usage.max,
            used: UsedTokens::of(usage),
            compact: usage.compact,
            recent_usage: usage.recent_usage.clone(),
            segments,
            history,
            warnings,
            facts,
        }
    }
}

/// 把攒着的那段消息落成一段
fn flush_messages(
    open: &mut Option<(usize, usize, u32, Vec<(ToolArtifactRef, u32)>)>,
    segments: &mut Vec<Segment>,
) {
    if let Some((start, count, tokens, artifacts)) = open.take() {
        segments.push(Segment::Messages {
            start,
            count,
            tokens,
            artifacts,
        });
    }
}

/// 消息里落盘产物的引用，连引用本身的 token
fn artifact_mentions(message: &crate::agent::message::AgentMessage) -> Vec<(ToolArtifactRef, u32)> {
    message
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolResult {
                artifact: Some(artifact),
                ..
            } => Some((
                artifact.clone(),
                estimate_text_tokens(&artifact.model_reference()),
            )),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::estimate::estimate_text_tokens;
    use crate::agent::message::AgentMessage;
    use crate::agent::runtime::context_usage::CompactStatus;
    use crate::agent::runtime::model_context::ModelContext;
    use crate::agent::tools::AgentToolSet;
    use crate::model::vocabulary::Tag;

    fn context(entries: Vec<ContextEntry>) -> ModelContext {
        ModelContext {
            system: String::new(),
            tool_set: AgentToolSet::empty(),
            entries,
        }
    }

    /// 用量快照按一份给定的估算与消息算出来：报告的 used 与分段读同一把尺子
    fn usage_of(context: &ModelContext) -> UsageSamples {
        let mut usage = crate::agent::context::ContextUsage::default();
        usage.reestimate_entries(context);
        usage.snapshot(1_000, CompactStatus::Idle)
    }

    fn tokens_of(message: &AgentMessage) -> u32 {
        estimate_tokens(std::slice::from_ref(message))
    }

    fn describe(
        context: &ModelContext,
        step: Option<u64>,
        summary_covered: Option<usize>,
    ) -> ContextReport {
        ContextReport::describe(ReportInput {
            step,
            usage: &usage_of(context),
            context,
            system_source: if step.is_some() {
                SystemSource::Default
            } else {
                SystemSource::Override
            },
            history: CompactionHistory::default(),
            summary_covered,
            warnings: Vec::new(),
        })
    }

    /// 声明总量越没越线按表自带的预算判：预算随表走，报告不再收第二个数
    #[test]
    fn tools_segment_is_over_budget_against_the_budget_the_set_was_resolved_with() {
        let registry = crate::tests::probe_registry();
        let tight = ModelContext {
            system: String::new(),
            tool_set: AgentToolSet::resolve(&registry, None, &[], "", "", 1),
            entries: Vec::new(),
        };
        let over_budget_of =
            |context: &ModelContext| match &describe(context, None, None).segments[1] {
                Segment::Tools { over_budget, .. } => *over_budget,
                other => panic!("第二段该是工具声明: {other:?}"),
            };
        assert!(over_budget_of(&tight), "声明比 1 个 token 多：越线");
        assert!(
            !over_budget_of(&context(Vec::new())),
            "空表预算不限（0）：不越线"
        );
    }

    /// 摘要与消息各成一段、按请求顺序排；环境项夹在中间时把消息切成两段。
    /// used 的分类与分段读同一把尺子
    #[test]
    fn segments_follow_the_request_order_and_split_around_a_summary() {
        let summary = AgentMessage::compact("摘要");
        let first = AgentMessage::user("一");
        let update = AgentMessage::user("二");
        let context = context(vec![
            ContextEntry::Runtime {
                initial: true,
                content: "环境".into(),
            },
            ContextEntry::Message(summary.clone()),
            ContextEntry::Message(first.clone()),
            ContextEntry::Runtime {
                initial: false,
                content: "更新".into(),
            },
            ContextEntry::Message(update.clone()),
        ]);
        let report = describe(&context, Some(3), Some(12));

        assert_eq!(report.step, Some(3));
        assert_eq!(report.budget_tokens, 1_000);
        let environment = estimate_text_tokens("环境") + estimate_text_tokens("更新");
        let messages = tokens_of(&first) + tokens_of(&update);
        assert_eq!(
            report.used,
            UsedTokens {
                total: environment + tokens_of(&summary) + messages,
                environment,
                summary: tokens_of(&summary),
                messages,
                ..UsedTokens::default()
            }
        );
        assert_eq!(
            report.segments,
            vec![
                Segment::System {
                    source: SystemSource::Default,
                    tokens: 0,
                },
                Segment::Tools {
                    sources: Vec::new(),
                    count: 0,
                    tokens: 0,
                    deferred_sources: Vec::new(),
                    over_budget: false,
                },
                Segment::Environment {
                    initial: true,
                    tokens: estimate_text_tokens("环境"),
                },
                Segment::Summary {
                    tokens: tokens_of(&summary),
                    covered_messages: Some(12),
                },
                Segment::Messages {
                    start: 1,
                    count: 1,
                    tokens: tokens_of(&first),
                    artifacts: Vec::new(),
                },
                Segment::Environment {
                    initial: false,
                    tokens: estimate_text_tokens("更新"),
                },
                Segment::Messages {
                    start: 2,
                    count: 1,
                    tokens: tokens_of(&update),
                    artifacts: Vec::new(),
                },
            ]
        );
    }

    /// 预览的报告不对应任何一步；连续的消息并成一段，起点是消息序列里的位置
    #[test]
    fn consecutive_messages_form_one_segment_and_preview_has_no_step() {
        let context = context(vec![
            ContextEntry::Message(AgentMessage::user("一")),
            ContextEntry::Message(AgentMessage::user("二")),
        ]);
        let report = describe(&context, None, None);
        assert_eq!(report.step, None);
        assert_eq!(
            report.segments[0],
            Segment::System {
                source: SystemSource::Override,
                tokens: 0
            }
        );
        assert_eq!(
            report.segments[2],
            Segment::Messages {
                start: 0,
                count: 2,
                tokens: report.used.messages,
                artifacts: Vec::new(),
            },
            "连续消息并成一段，起点是消息序列里的位置"
        );
    }

    /// 报告的 facts 是有效消息上全部标签的一次扫描：按消息顺序、带消息位置；
    /// 没有标签的消息不占位，环境项不计位置
    #[test]
    fn facts_collect_every_tag_in_message_order() {
        let seen = |key: &str| Tag::new("file.seen", key, serde_json::json!({ "version": "v1" }));
        let tagged = AgentMessage::tool_results(vec![
            ContentBlock::ToolResult {
                tool_use_id: "t1".into(),
                content: vec![ContentBlock::Text { text: "ok".into() }],
                is_error: false,
                artifact: None,
                task_id: None,
                tags: vec![seen("a.rs")],
            },
            ContentBlock::ToolResult {
                tool_use_id: "t2".into(),
                content: vec![ContentBlock::Text { text: "ok".into() }],
                is_error: false,
                artifact: None,
                task_id: None,
                tags: vec![seen("b.rs")],
            },
        ]);
        let context = context(vec![
            ContextEntry::Message(AgentMessage::user("问题")),
            ContextEntry::Runtime {
                initial: false,
                content: "更新".into(),
            },
            ContextEntry::Message(tagged),
            ContextEntry::Message(AgentMessage::user("后续")),
        ]);
        let report = describe(&context, None, None);

        assert_eq!(
            report.facts,
            vec![TaggedMessage {
                seq: 1,
                tags: vec![seen("a.rs"), seen("b.rs")],
            }]
        );
    }

    /// 工具变化 Notice 按普通消息段计（含完整定义估算），不计摘要也不计 tags
    #[test]
    fn tool_change_notice_counts_in_messages_segment() {
        let notice = AgentMessage::tool_change(
            vec![crate::model::ToolDef {
                name: "grep".into(),
                description: "搜索".into(),
                input_schema: serde_json::json!({ "type": "object" }),
            }],
            Vec::new(),
            "工具变化",
        );
        let context = context(vec![ContextEntry::Message(notice.clone())]);
        let report = describe(&context, Some(1), None);
        let tokens = tokens_of(&notice);
        assert_eq!(
            report.used,
            UsedTokens {
                total: tokens,
                messages: tokens,
                ..UsedTokens::default()
            }
        );
        assert_eq!(
            report.segments[2],
            Segment::Messages {
                start: 0,
                count: 1,
                tokens,
                artifacts: Vec::new(),
            }
        );
        assert!(report.facts.is_empty());
    }
}
