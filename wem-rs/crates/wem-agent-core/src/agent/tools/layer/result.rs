use crate::model::vocabulary::{ContentBlock, Tag, ToolArtifactRef};
use serde::{Deserialize, Serialize};

use super::artifact_store::ArtifactStore;

use crate::agent::estimate::tokens_to_chars;

/// 工具结果的三种落点。
///
/// 区分它们的原因：连续失败保护只数 Fault——「模型在重复犯同一个操作错误」；
/// 命令跑了退出码非零、文件没找到这类坏消息是正常工作的一部分，模型据此
/// 换招，不该被失败保护误杀。is_error() 是给模型看的投影：Fault、Denied 与
/// Done{bad} 都标红。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// 工具没干成：参数错、内部异常——计入连续失败保护
    Fault,
    /// 被拦下：权限拒绝、不在当前可用集合、审批被拒。给模型标红，
    /// 但不计入连续失败（用户把关是正常路径，不是模型出错）
    Denied,
    /// 工具干完了，结果可能不好（命令退出码非零、文件没找到、网络失败）——不计入
    Done { bad: bool },
}

impl Outcome {
    /// 给模型看的错误标记（Fault、Denied、Done{bad} 都算）
    pub fn is_error(&self) -> bool {
        matches!(
            self,
            Outcome::Fault | Outcome::Denied | Outcome::Done { bad: true }
        )
    }
    pub fn is_fault(&self) -> bool {
        matches!(self, Outcome::Fault)
    }
}

/// executor 组装成协议层 ContentBlock::ToolResult 时，文字成 Text 子块、图片成
/// Image 子块（read_file 读图片、截图类工具产出图片，带摆正后的显示尺寸）。
/// 图片不走字符额度截断——大小防线在产出侧（read_file 限 50MB）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub content: String,
    /// 附带的 Image 子块（空 = 纯文字结果，绝大多数工具）；只装 Image 块
    #[serde(default)]
    pub images: Vec<ContentBlock>,
    /// 完整结果落盘后的引用；context 投影时转为模型可见文本。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub artifact: Option<ToolArtifactRef>,
    /// 正文已经就是本会话的落盘产物（read_file 把 artifact 读回来）。这类结果
    /// 不能再落盘：再落一次只会得到「artifact 的 artifact」，模型在预览之间循环。
    ///
    /// 这是结果的属性而不是工具的属性——同一个 read_file 读普通大文件时照样该
    /// 落盘，所以判据随每次调用算，不能挂在工具声明上。
    #[serde(default)]
    pub from_artifact: bool,
    /// 这次工具调用把活转成了后台任务时，任务的 id（其余情况 None）。
    /// 客户端凭它把任务卡挂到发起它的那条消息后面，不再去正文里搜 id
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub outcome: Outcome,
    /// 工具交回的机器可读事实（见 vocabulary 的 tag）。记录器把每条结果的标签
    /// 放进它那个 ToolResult 块，随消息落盘与重放；错误结果也可以带——失败的事实
    /// 也是事实，贴不贴由工具决定
    #[serde(default)]
    pub tags: Vec<Tag>,
}

impl ToolResult {
    pub fn ok(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            images: Vec::new(),
            artifact: None,
            from_artifact: false,
            task_id: None,
            outcome: Outcome::Done { bad: false },
            tags: Vec::new(),
        }
    }
    /// 工具没干成（参数错、内部异常）——计入连续失败保护
    pub fn error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            images: Vec::new(),
            artifact: None,
            from_artifact: false,
            task_id: None,
            outcome: Outcome::Fault,
            tags: Vec::new(),
        }
    }
    pub fn denied(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            images: Vec::new(),
            artifact: None,
            from_artifact: false,
            task_id: None,
            outcome: Outcome::Denied,
            tags: Vec::new(),
        }
    }
    /// 干完了但结果不好：给模型标红，不计入连续失败保护
    pub fn soft_error(content: impl Into<String>) -> Self {
        Self {
            content: content.into(),
            images: Vec::new(),
            artifact: None,
            from_artifact: false,
            task_id: None,
            outcome: Outcome::Done { bad: true },
            tags: Vec::new(),
        }
    }
    /// 文字 + 图片的成功结果（图片块指向快照路径，投影时按绝对路径读）
    pub fn ok_with_images(content: impl Into<String>, images: Vec<ContentBlock>) -> Self {
        Self {
            content: content.into(),
            images,
            artifact: None,
            from_artifact: false,
            task_id: None,
            outcome: Outcome::Done { bad: false },
            tags: Vec::new(),
        }
    }
    /// 记下这次调用转成的后台任务 id（只有后台化的工具结果才有）
    pub fn with_task_id(mut self, task_id: Option<String>) -> Self {
        self.task_id = task_id;
        self
    }
    /// 贴上事实标签：随结果消息落盘，成为账上「模型看过什么」的依据
    pub fn with_tags(mut self, tags: Vec<Tag>) -> Self {
        self.tags = tags;
        self
    }
    /// 给模型看的错误标记
    pub fn is_error(&self) -> bool {
        self.outcome.is_error()
    }

    /// 把过大的正文收缩为预览。
    ///
    /// 第一次收缩会把完整正文落盘并生成 artifact；之后再次收缩只缩短预览，
    /// 始终保留指向原始全文的 artifact，避免批级预算把单工具全文降级成
    /// “预览的预览”。
    pub async fn spill(&mut self, store: &dyn ArtifactStore) {
        self.spill_with_preview(store, SPILL_PREVIEW_CHARS).await;
    }

    /// 批级预算可把预览压到剩余额度以内；已有 artifact 不会被覆盖。
    pub(crate) async fn spill_with_preview(
        &mut self,
        store: &dyn ArtifactStore,
        preview_chars: usize,
    ) {
        if self.artifact.is_some() {
            self.content = truncate_preview(&self.content, preview_chars);
            return;
        }

        // 落盘失败保留完整正文并放弃 artifact，不把成功的工具调用变成错误
        let Ok(artifact) = store.put_text(&self.content).await else {
            return;
        };
        self.content = truncate_preview(&self.content, preview_chars);
        self.artifact = Some(artifact);
    }
}

// ─── 落盘阈值 ────────────────────────────────────────────────

/// 落盘预览的字符上限。预览的唯一用途是让模型判断「要不要去读全文」：2000 字
/// 连一个函数体或一条报错的上下文都不够，模型只能再读一次全文，白多一次往返。
/// 8000 字约 2k token（200k 窗口的 1%），而且只在结果真的落盘时才出现
pub const SPILL_PREVIEW_CHARS: usize = 8_000;

/// 多大的结果值得落盘：占掉窗口的这个比例就折叠（%）。
/// 5% 是「一条结果就能吃掉窗口二十分之一」的量级——几条并排就会把窗口吃穿
const SPILL_LIMIT_PERCENT_OF_WINDOW: usize = 5;

/// 落盘阈值下限（字符）。小窗口按比例折算会掉到几千字符（32k 窗口 → 6.4k），
/// 一条普通的编译错误或 grep 结果就落盘，模型看过预览照样要再读一次全文——
/// 落盘这时只多了一次往返。2 万字的依据：本仓开发库 22563 条真实工具结果，
/// p90 = 7.4k、p99 = 28k 字符，2 万字以上只占 2.2%——普通结果（读一段代码、
/// 跑一条命令、打一个补丁）都在这个量以内
const SPILL_LIMIT_FLOOR_CHARS: usize = 20_000;

/// 结果落盘阈值：多大的结果才值得落盘，随上下文窗口走。
/// 固定值两头都不对：5 万字符在 32k 窗口上占四成（一条结果就顶掉半壁），
/// 在 200k 窗口上又只占 6%（它把大批结果留在主历史里，批级占用压不住）
///
/// 这是「一条结果能有多大」的唯一一把尺子：出口截断（metering/validate）也取
/// 它。超过它才落盘，没超过它的结果就必须完整发出去——两处各拿一个数的话，
/// 中间那一段会既落不了盘、又在出口被切掉。
pub fn spill_limit_chars(context_budget_tokens: u32) -> usize {
    (tokens_to_chars(context_budget_tokens) * SPILL_LIMIT_PERCENT_OF_WINDOW / 100)
        .max(SPILL_LIMIT_FLOOR_CHARS)
}

/// 一条 ToolResult 消息能占多少字符：单条结果能占的量（spill_limit_chars）
/// × 这条消息里几条结果。
///
/// 为什么是乘出来的：spill_limit_chars 管「一条结果能有多大」，这里管「同一批结果
/// 合起来能带多少」。一批的总量不该超过单条上限乘条数——超出它的部分既不会落盘
///（单条都没超阈值），又会在组装出口被切掉，模型既没有全文也没有路径。
///
/// 产出侧（批级落盘，按批宽 MAX_TOOL_CONCURRENCY 算）与出口侧（截断，按消息里
/// 实际条数算）共用这一个式子，两处的尺子才是同一把。
pub(crate) fn tool_message_budget(context_budget_tokens: u32, results: usize) -> usize {
    spill_limit_chars(context_budget_tokens) * results
}

fn truncate_preview(content: &str, max_chars: usize) -> String {
    let original_chars = content.chars().count();
    if original_chars <= max_chars {
        return content.to_string();
    }
    let hard_end = content
        .char_indices()
        .nth(max_chars)
        .map_or(content.len(), |(index, _)| index);
    let line_end = content[..hard_end]
        .rfind('\n')
        .filter(|index| content[..*index].chars().count() >= max_chars / 2);
    let cut = line_end.unwrap_or(hard_end);
    let preview_bytes = cut;
    format!(
        "{}\n\n[... truncated: original {} bytes / {} chars, preview {} bytes]",
        &content[..cut],
        content.len(),
        original_chars,
        preview_bytes
    )
}

#[cfg(test)]
mod tests {
    use super::{SPILL_LIMIT_FLOOR_CHARS, SPILL_PREVIEW_CHARS, ToolResult};
    use crate::agent::tools::MemoryArtifactStore;
    use crate::model::vocabulary::ToolArtifactRef;

    #[tokio::test]
    async fn spill_returns_a_structured_artifact_reference() {
        // 正文要长过预览上限，落盘后才会真的出现截断
        let content = "0123456789".repeat(1_000);
        let mut result = ToolResult::ok(content.clone());

        let store = MemoryArtifactStore::default();
        result.spill(&store).await;

        let artifact = result.artifact.expect("artifact should be saved");
        assert_eq!(artifact.original_bytes, content.len() as u64);
        assert_eq!(
            store.text(std::path::Path::new(&artifact.path)).as_deref(),
            Some(content.as_str())
        );
        assert!(result.content.contains("[... truncated"));
    }

    #[tokio::test]
    async fn repeated_spill_keeps_the_original_artifact() {
        let original = ToolArtifactRef {
            path: "memory:original.txt".into(),
            original_bytes: 100_000,
        };
        let mut result = ToolResult::ok("x".repeat(10_000));
        result.artifact = Some(original.clone());

        result.spill(&MemoryArtifactStore::default()).await;

        assert_eq!(result.artifact, Some(original));
        assert!(result.content.len() < 10_000);
        assert!(result.content.contains("[... truncated"));
    }

    #[tokio::test]
    async fn spill_failure_keeps_the_full_content() {
        let content = "x".repeat(10_000);
        let mut result = ToolResult::ok(content.clone());

        result.spill(&crate::tests::FailingArtifactStore).await;

        assert!(result.artifact.is_none());
        assert_eq!(result.content, content);
    }

    #[tokio::test]
    async fn spill_preview_keeps_the_configured_cap() {
        let content = "0123456789".repeat(2_000);
        let mut result = ToolResult::ok(content.clone());

        result.spill(&MemoryArtifactStore::default()).await;

        // split 至少产出一段：取不到首段是不可能的
        let head = result.content.split("\n\n[...").next().unwrap_or_default();
        assert_eq!(head.chars().count(), SPILL_PREVIEW_CHARS);
        assert!(content.starts_with(head));
    }

    #[test]
    fn spill_limit_floors_on_a_small_window() {
        // 32k 窗口按 5% 只有 6.4k 字符，比下限低一个量级
        assert!(super::tokens_to_chars(32_000) * 5 / 100 < SPILL_LIMIT_FLOOR_CHARS);
        assert_eq!(super::spill_limit_chars(32_000), SPILL_LIMIT_FLOOR_CHARS);
    }

    #[test]
    fn spill_limit_follows_a_large_window() {
        assert_eq!(super::spill_limit_chars(200_000), 40_000);
    }

    #[test]
    fn tool_message_budget_scales_with_the_result_count() {
        assert_eq!(super::tool_message_budget(200_000, 1), 40_000);
        assert_eq!(super::tool_message_budget(200_000, 8), 320_000);
        assert_eq!(super::tool_message_budget(32_000, 8), 160_000);
    }

    #[test]
    fn preview_prefers_a_nearby_line_boundary() {
        let head = "a".repeat(SPILL_PREVIEW_CHARS - 500);
        let content = format!("{}\n{}", head, "b".repeat(1_500));
        let preview = super::truncate_preview(&content, SPILL_PREVIEW_CHARS);

        assert!(preview.starts_with(&head));
        assert!(!preview.contains(&"b".repeat(10)));
        assert!(preview.contains("[... truncated:"));
    }

    /// 任务 id 只有后台化的工具结果才有；普通结果一律 None（不编一个）
    #[test]
    fn only_a_backgrounded_result_carries_a_task_id() {
        assert_eq!(ToolResult::ok("done").task_id, None);
        assert_eq!(ToolResult::error("boom").task_id, None);
        assert_eq!(
            ToolResult::ok("background task t-1 started")
                .with_task_id(Some("t-1".to_string()))
                .task_id
                .as_deref(),
            Some("t-1")
        );
    }

    /// 标签默认为空，贴上的原样带着；错误结果也可以带（失败的事实也是事实）
    #[test]
    fn tags_default_to_empty_and_ride_along_on_any_outcome() {
        let tag = crate::model::vocabulary::Tag::new("probe.seen", "a", serde_json::json!(1));
        assert!(ToolResult::ok("done").tags.is_empty());
        assert_eq!(
            ToolResult::error("boom").with_tags(vec![tag.clone()]).tags,
            vec![tag]
        );
    }
}
