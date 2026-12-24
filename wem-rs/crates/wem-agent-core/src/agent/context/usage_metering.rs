//! 字符估算 + provider 真实 usage 校准 + 快照。
//!
//! 估算按 ASCII 比例分档（ASCII 约 4 字节/token，CJK 约 1 字/token）；每轮 provider 返回真实
//! input_tokens 时对账校准，快照是 context% 显示的唯一真数。

use std::collections::VecDeque;

use crate::agent::estimate::{estimate_text_tokens, estimate_tool, estimate_tools};
use crate::agent::message::{AgentMessage, MessageKind};
use crate::agent::runtime::{CompactStatus, ContextEntry, ModelContext, UsageSample, UsageSamples};
use crate::model::vocabulary::ContentBlock;

/// 图片长边折算上限：Anthropic 视觉输入把长边超过 1568 的图折到 1568 计费
const IMAGE_LONG_EDGE: u32 = 1568;
/// Anthropic 图片 token 口径：宽 × 高 / 750（OpenAI high-detail 分块后的量级
/// 与它接近）；这里只做预算预判，不做计费
const IMAGE_TOKENS_PER_PIXEL_DIVISOR: u32 = 750;
/// 没有尺寸的老记录的兜底：按典型截图 1568×1176 折算（1568×1176/750）
const IMAGE_TOKENS: u32 = IMAGE_LONG_EDGE * 1176 / IMAGE_TOKENS_PER_PIXEL_DIVISOR;
const USAGE_SAMPLE_CAPACITY: usize = 64;
const RECENT_USAGE_SAMPLE_LIMIT: usize = 20;

/// 一次 provider 对账：真实 input_tokens，以及建立锚点那一刻的本地估算。
/// 此后估算长多少，占用就跟着涨多少——这是「估算总是偏小」的补偿项
#[derive(Debug, Clone, Copy)]
struct Calibration {
    input_tokens: u32,
    estimated_at: u32,
}

/// 本地估算的分项。消息项随视图变（折叠、整表替换），其余四项只在组装时算
#[derive(Debug, Default, Clone, Copy)]
struct Estimate {
    system: u32,
    tools: u32,
    runtime: u32,
    messages: u32,
}

impl Estimate {
    fn total(&self) -> u32 {
        self.system + self.tools + self.runtime + self.messages
    }
}

/// 上下文占用（ContextManager 内部持有的唯一计量）。
///
/// 对外只有一个问题有答案：占了多少（used）。估算与校准是它内部的两项，不各自
/// 公开成能被外部拿去比较的方法——同一个量给两个答案，压缩触发就会读一个、
/// 压完的判据读另一个。
///
/// 视图一变（折叠、整表替换、清空）必须成对做两件事：作废锚点（旧锚点描述的
/// 那份上下文已经不存在，留着它占用会钉在折叠前的大值上），再按新视图重算。
#[derive(Debug, Default, Clone)]
pub struct ContextUsage {
    /// 最近一次 provider 真实 usage 的对账点（None = 只有本地估算）
    calibration: Option<Calibration>,
    estimate: Estimate,
    /// 按来源的分账（消息分项，降序；snapshot 携带）
    by_kind: Vec<(MessageKind, u32)>,
    recent_samples: VecDeque<UsageSample>,
}

impl ContextUsage {
    /// 占用了多少 —— 唯一出口。压缩决策、状态栏、/status 读的都是它
    pub fn used(&self) -> u32 {
        let estimate = self.estimate.total();
        match self.calibration {
            Some(calibration) => calibration
                .input_tokens
                .saturating_add(estimate.saturating_sub(calibration.estimated_at)),
            None => estimate,
        }
    }

    /// 记录对账锚点。调用方必须先过滤空回报（model::vocabulary::has_any）：四个分量
    /// 全 0 时这里会记下一次无意义的校准。
    pub fn calibrate(
        &mut self,
        input_tokens: u32,
        output_tokens: u32,
        cached_input_tokens: u32,
        cache_creation_input_tokens: u32,
        context_budget_tokens: u32,
    ) {
        let estimated_at = self.estimate.total();
        self.calibration = Some(Calibration {
            input_tokens,
            estimated_at,
        });
        let sample = UsageSample {
            input_tokens,
            output_tokens,
            cached_input_tokens,
            cache_creation_input_tokens,
            context_used: input_tokens,
            context_budget_tokens,
            system_tokens: self.estimate.system,
            tools_tokens: self.estimate.tools,
            runtime_tokens: self.estimate.runtime,
            messages_tokens: self.estimate.messages,
        };
        self.recent_samples.push_back(sample);
        if self.recent_samples.len() > USAGE_SAMPLE_CAPACITY {
            self.recent_samples.pop_front();
        }
    }

    /// 锚点作废（视图变了：折叠、整表替换、清空）：旧锚点对应的输入已不存在
    pub fn reset_anchor(&mut self) {
        self.calibration = None;
    }

    /// 记账填满（超预算兜底用）：provider 报告超长说明真实用量 ≥ 预算，
    /// 把锚点填到上限——防「同一条超长请求被反复重发」
    ///（Codex 的教训：不填账就分不清「压缩后还超」和「估算没跟上」）。
    /// 锚点按当前估算建立，所以填满后 used 恒等于窗口上限：下一步组装预判必然触线
    pub fn fill_to_max(&mut self, max: u32) {
        self.calibration = Some(Calibration {
            input_tokens: max,
            estimated_at: self.estimate.total(),
        });
    }

    /// 快照：界面与 /status 的形状。used 取自 used()，不另算一份
    pub fn snapshot(&self, max: u32, compact: CompactStatus) -> UsageSamples {
        let used = self.used();
        UsageSamples {
            used,
            max,
            compact,
            by_kind: self.by_kind.clone(),
            system_tokens: self.estimate.system,
            tools_tokens: self.estimate.tools,
            runtime_tokens: self.estimate.runtime,
            messages_tokens: self.estimate.messages,
            last_usage: self.recent_samples.back().copied(),
            recent_usage: self
                .recent_samples
                .iter()
                .rev()
                .take(RECENT_USAGE_SAMPLE_LIMIT)
                .copied()
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect(),
        }
    }

    /// 按 ModelContext 重新计算估算（组装管线每圈调用一次）。
    /// system 与工具声明从字段取——它们恒在且唯一，不是条目
    pub fn reestimate_entries(&mut self, context: &ModelContext) {
        let mut estimate = Estimate::default();
        estimate.system = estimate_text_tokens(&context.system);
        estimate.tools = estimate_tools(context.tool_set.defs());
        for entry in &context.entries {
            match entry {
                ContextEntry::Runtime { content, .. } => {
                    estimate.runtime += estimate_text_tokens(content);
                }
                // 消息单独分账（tally_messages）：条目里混着固定项，一起数会把
                // 两种口径搅进一个循环
                ContextEntry::Message(_) => {}
            }
        }
        let (messages, by_kind) =
            tally_messages(context.entries.iter().filter_map(|entry| match entry {
                ContextEntry::Message(message) => Some(message),
                _ => None,
            }));
        estimate.messages = messages;
        self.estimate = estimate;
        self.by_kind = by_kind;
    }

    /// 只按消息视图重算消息项（视图折叠 / 整表替换后立刻调用）。
    /// 固定项（system、工具声明、环境、hook）保持上次组装的值——折叠改的是
    /// 消息，不是它们；清零会让占用凭空掉一截，等下次组装再涨回来
    pub fn reestimate_view(&mut self, view: &[AgentMessage]) {
        let (messages, by_kind) = tally_messages(view.iter());
        self.estimate.messages = messages;
        self.by_kind = by_kind;
    }
}

/// 消息的分账：总量 + 按来源降序（吃掉预算最多的来源排前面）
fn tally_messages<'a>(
    messages: impl Iterator<Item = &'a AgentMessage>,
) -> (u32, Vec<(MessageKind, u32)>) {
    let mut total = 0u32;
    let mut by_kind: Vec<(MessageKind, u32)> = Vec::new();
    for message in messages {
        let tokens = estimate_message_tokens(message);
        total += tokens;
        match by_kind.iter_mut().find(|(kind, _)| kind == message.kind()) {
            Some((_, value)) => *value += tokens,
            None => by_kind.push((message.kind().clone(), tokens)),
        }
    }
    by_kind.sort_by_key(|(_, value)| std::cmp::Reverse(*value));
    (total, by_kind)
}

/// 单条消息的估算：分账、热区边界与总量估算共用这一个口径
pub(crate) fn estimate_message_tokens(message: &AgentMessage) -> u32 {
    let mut total = 0u32;
    for block in message.content() {
        match block {
            ContentBlock::Text { text } => total += estimate_text_tokens(text),
            // 思考链占真实 token（工具轮还会回传），按同口径估算
            ContentBlock::Thinking { text, .. } => total += estimate_text_tokens(text),
            ContentBlock::ToolUse { name, input, .. } => {
                total += estimate_text_tokens(name);
                total += estimate_text_tokens(&input.to_string());
            }
            ContentBlock::ToolResult {
                content, artifact, ..
            } => {
                for sub in content {
                    match sub {
                        ContentBlock::Text { text } => total += estimate_text_tokens(text),
                        ContentBlock::Image { width, height, .. } => {
                            total += estimate_image_tokens(*width, *height);
                        }
                        _ => {}
                    }
                }
                if let Some(artifact) = artifact {
                    total += estimate_text_tokens(&artifact.model_reference());
                }
            }
            ContentBlock::Image { width, height, .. } => {
                total += estimate_image_tokens(*width, *height);
            }
            // 两侧完整定义都按工具声明同一把尺子估；None 档实际不发送这些定义，
            // 偏保守高估（宁可提前压缩）
            ContentBlock::ToolChange { added, removed } => {
                total += added.iter().map(estimate_tool).sum::<u32>();
                total += removed.iter().map(estimate_tool).sum::<u32>();
            }
        }
    }
    total
}

pub fn estimate_tokens(messages: &[AgentMessage]) -> u32 {
    messages.iter().map(estimate_message_tokens).sum()
}

/// 单张图片的 token 估算：有尺寸按宽×高/750，长边超 1568 先等比折到 1568；
/// 没有尺寸（老记录）退回典型截图常量
fn estimate_image_tokens(width: Option<u32>, height: Option<u32>) -> u32 {
    let (Some(width), Some(height)) = (width, height) else {
        return IMAGE_TOKENS;
    };
    if width == 0 || height == 0 {
        return IMAGE_TOKENS;
    }
    let (mut width, mut height) = (u64::from(width), u64::from(height));
    let long = width.max(height);
    if long > u64::from(IMAGE_LONG_EDGE) {
        let scale = f64::from(IMAGE_LONG_EDGE) / long as f64;
        width = ((width as f64 * scale).round() as u64).max(1);
        height = ((height as f64 * scale).round() as u64).max(1);
    }
    let tokens = width * height / u64::from(IMAGE_TOKENS_PER_PIXEL_DIVISOR);
    (tokens as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::estimate_message_tokens;
    use super::{
        AgentMessage, CompactStatus, ContextEntry, ContextUsage, MessageKind, ModelContext,
        RECENT_USAGE_SAMPLE_LIMIT,
    };
    use crate::agent::estimate::{estimate_text_tokens, estimate_tool, estimate_tools};
    use crate::agent::tools::{AgentToolSet, ToolRegistry};
    use crate::model::ToolDef;
    use crate::model::vocabulary::ContentBlock;

    /// 只关心条目的测试上下文：空 system、空工具面（两项估算都为 0）
    fn context_of(entries: Vec<ContextEntry>) -> ModelContext {
        ModelContext {
            system: String::new(),
            tool_set: AgentToolSet::resolve(&ToolRegistry::new(), Some(&[]), &[], "", "", 0),
            entries,
        }
    }

    /// 估算到 1 字 1 token 的一段正文（CJK 按字计）
    fn prose(units: usize) -> AgentMessage {
        AgentMessage::user("字".repeat(units))
    }

    /// 显示与压缩触发必须同源：provider 记的 token 比本地估算多时 used 采信
    /// provider 数；此后视图每长一 token，占用跟着长一 token
    #[test]
    fn used_prefers_calibrated_provider_tokens() {
        let mut usage = ContextUsage::default();
        usage.calibrate(900_000, 10, 0, 0, 1_000_000);
        assert_eq!(usage.used(), 900_000);
        usage.reestimate_view(&[prose(1_000)]);
        assert_eq!(usage.used(), 901_000, "锚点 + 视图增量");
        assert_eq!(
            usage.snapshot(1_000_000, CompactStatus::default()).used,
            usage.used()
        );
    }

    /// 视图变了锚点就作废：旧锚点描述的那份上下文已经不在，留着它占用会钉在
    /// 折叠前那个大值上（每次压缩都被误判压不动）
    #[test]
    fn reset_anchor_falls_back_to_the_estimate_of_the_view() {
        let mut usage = ContextUsage::default();
        usage.reestimate_view(&[prose(100)]);
        usage.calibrate(120, 0, 0, 0, 1_000);
        assert_eq!(usage.used(), 120);

        usage.reestimate_view(&[prose(150)]);
        assert_eq!(usage.used(), 170, "锚点 + 视图增量");

        usage.reset_anchor();
        assert_eq!(usage.used(), 150, "锚点作废后只剩估算");
    }

    /// 折叠后只重算消息项：system 与工具声明没变，不该被清零
    #[test]
    fn reestimate_view_keeps_the_fixed_buckets() {
        let mut usage = ContextUsage::default();
        usage.reestimate_entries(&ModelContext {
            system: "字".repeat(100),
            ..context_of(vec![ContextEntry::Message(prose(100))])
        });
        assert_eq!(usage.used(), 200);

        usage.reestimate_view(&[prose(10)]);

        let snapshot = usage.snapshot(1_000, CompactStatus::Idle);
        assert_eq!(snapshot.system_tokens, 100);
        assert_eq!(snapshot.messages_tokens, 10);
        assert_eq!(snapshot.used, 110);
    }

    #[test]
    fn tool_schema_is_part_of_the_context_estimate() {
        let tools = vec![ToolDef {
            name: "read_file".into(),
            description: "read a file".into(),
            input_schema: serde_json::json!({
                "type": "object",
                "properties": {"path": {"type": "string"}}
            }),
        }];
        assert!(estimate_tools(&tools) > 0);
    }

    #[test]
    fn fill_to_max_pins_used_at_the_budget() {
        let mut usage = ContextUsage::default();
        usage.reestimate_view(&[prose(321)]);
        usage.fill_to_max(1_000);

        assert_eq!(usage.used(), 1_000);
    }

    #[test]
    fn usage_samples_are_bounded_and_snapshot_returns_recent_tail() {
        let mut usage = ContextUsage::default();
        for i in 1..=25u32 {
            usage.reestimate_entries(&ModelContext {
                system: format!("system {i} {}", "x".repeat(i as usize)),
                ..context_of(Vec::new())
            });
            usage.calibrate(i, i + 1, i.saturating_sub(1), i.saturating_sub(2), 1_000);
        }

        let snapshot = usage.snapshot(1_000, CompactStatus::Idle);

        assert_eq!(snapshot.recent_usage.len(), RECENT_USAGE_SAMPLE_LIMIT);
        assert_eq!(
            snapshot.last_usage.expect("有样本").input_tokens,
            25,
            "最近一次上报的是最后那条"
        );
        assert_eq!(snapshot.recent_usage.first().unwrap().input_tokens, 6);
    }

    /// ToolChange 的完整定义按工具声明同一把尺子计入消息分账（保守高估），
    /// 消息归 Notice
    #[test]
    fn tool_change_blocks_count_as_tool_definitions_under_notice() {
        let added = ToolDef {
            name: "grep".into(),
            description: "搜索".into(),
            input_schema: serde_json::json!({ "type": "object" }),
        };
        let removed = ToolDef {
            name: "read_file".into(),
            description: "读文件".into(),
            input_schema: serde_json::json!({ "type": "object" }),
        };
        let notice =
            AgentMessage::tool_change(vec![added.clone()], vec![removed.clone()], "工具变化");
        let expected =
            estimate_text_tokens("工具变化") + estimate_tool(&added) + estimate_tool(&removed);
        assert_eq!(super::estimate_message_tokens(&notice), expected);

        let mut usage = ContextUsage::default();
        usage.reestimate_view(&[notice]);
        let snapshot = usage.snapshot(1_000, CompactStatus::Idle);
        assert_eq!(snapshot.messages_tokens, expected);
        assert_eq!(snapshot.by_kind, vec![(MessageKind::Notice, expected)]);
    }

    /// 带尺寸的图按宽×高/750 估算；长边超 1568 先等比折算；无尺寸退回 1568×1176 常量
    #[test]
    fn image_tokens_follow_dimensions_and_clamp_to_long_edge() {
        let dimensions = |width, height| {
            estimate_message_tokens(&AgentMessage::user_blocks(vec![ContentBlock::Image {
                path: "shot.png".into(),
                width,
                height,
            }]))
        };
        assert_eq!(
            dimensions(Some(800), Some(600)),
            640,
            "800×600 → 480000/750"
        );
        assert_eq!(
            dimensions(Some(3136), Some(2352)),
            dimensions(Some(1568), Some(1176)),
            "长边超 1568 先折到 1568×1176"
        );
        let expected_constant = 1568 * 1176 / 750;
        assert_eq!(dimensions(None, None), expected_constant, "无尺寸退常量");
        assert_eq!(
            dimensions(Some(1568), Some(1176)),
            expected_constant,
            "典型截图与常量同值"
        );
    }

    /// 工具结果里的图片子块与消息顶层图片走同一个公式
    #[test]
    fn tool_result_image_subblocks_use_the_same_estimate() {
        let text_tokens = estimate_text_tokens("ok");
        let message = AgentMessage::tool_results(vec![ContentBlock::ToolResult {
            tool_use_id: "t1".into(),
            content: vec![
                ContentBlock::Text { text: "ok".into() },
                ContentBlock::Image {
                    path: "shot.png".into(),
                    width: Some(800),
                    height: Some(600),
                },
            ],
            is_error: false,
            artifact: None,
            task_id: None,
            tags: Vec::new(),
        }]);
        assert_eq!(estimate_message_tokens(&message), text_tokens + 640);
    }
}
