//! ContextManager — 循环与运行时面前的上下文接口，按谁来问分三组。
//!
//! 上下文怎么装配、怎么压缩、怎么计量是实现的事（wem-agent 的 agent::context）；
//! 内核在这里只说清它要问的几类问题：
//! - 账：消息怎么进有效视图（会话与 fork 问）
//! - 组装：这一步发给模型什么、占了多少（循环与会话的预览问）
//! - 维护：压缩在固定点怎么触发、配置怎么热重载（循环与会话问）
//! - 查询：此刻的报告（账对外的唯一读模型；对外一律经它取数）
//!
//! 管理器不保管 agent 的每步输入：额度、这一步算好的工具表、用户上下文、名册、第几步
//! 都随组装请求进来，由运行时持有；它不认识工具注册表。压缩的配置（压缩线、保留
//! 尾部、压不动上限、环境层开关）是管理器自己的：出生时随工厂给它，运行中经
//! reconfigure 换（热重载）。
//! 压缩的三个入口（后台触发、手动、超窗恢复）合成一个方法加一个模式枚举：
//! 三种调用是三件事，用枚举区分，不用三个方法。
//!
//! 实现由装配方经组件集 ComponentSet 的出生工厂（ContextManagerFactory）交进来，
//! 内核不认识具体类型。锁在实现内部：方法都是 &self，调用方只拿共享句柄。

use std::sync::Arc;

use tokio_util::sync::CancellationToken;

use crate::agent::message::AgentMessage;
use crate::agent::runtime::context_report::ContextReport;
use crate::agent::runtime::model_context::{AssembleRequest, Assembled, AssemblyMode};
use crate::agent::runtime::recorder::RunRecorder;
use crate::model::ModelApi;
use crate::model::vocabulary::{ContentBlock, Tag, Usage};

/// 上下文管理器的共享句柄。锁在实现内部：组装期间其余调用排队，审批 / 去重等
/// 运行时操作走运行时自己的锁，不被阻塞；压缩的模型调用不在锁里（实现保证）
pub type ContextHandle = Arc<dyn ContextManager>;

/// 账上一条带标签的有效消息：seq 是它在有效消息列表里的位置（从 0 起），
/// tags 是命中查询的那些标签
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaggedMessage {
    pub seq: u64,
    pub tags: Vec<Tag>,
}

/// 一条消息里的全部标签（按块序）：标签挂在工具结果块上，随块的去留
pub fn message_tags(message: &AgentMessage) -> impl Iterator<Item = &Tag> {
    message
        .content()
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolResult { tags, .. } => Some(tags.as_slice()),
            _ => None,
        })
        .flatten()
}

/// 在一份有效消息里按标签筛选：kind 与 key 都是可选的筛子，None = 不按它筛。
/// 只扫传入的列表、不克隆消息——账的查询口（tagged）与它的测试替身共用这一份判法
pub fn collect_tagged(
    messages: &[AgentMessage],
    kind: Option<&str>,
    key: Option<&str>,
) -> Vec<TaggedMessage> {
    messages
        .iter()
        .enumerate()
        .filter_map(|(seq, message)| {
            let tags: Vec<Tag> = message_tags(message)
                .filter(|tag| {
                    kind.is_none_or(|kind| tag.kind == kind) && key.is_none_or(|key| tag.key == key)
                })
                .cloned()
                .collect();
            (!tags.is_empty()).then(|| TaggedMessage {
                seq: seq as u64,
                tags,
            })
        })
        .collect()
}

/// 压缩的三种调用
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactMode {
    /// 触发点（用量校准后 / 装配出口估算后）：过了压缩线就起后台摘要，下个 step
    /// 边界应用。去重、压不动上限、压缩模型用哪个接口都在实现里；run_api 是本轮
    /// 正在用的接口，压缩模型没配时沿用。不起也不报错
    Background,
    /// 手动压缩（/compact）：同步摘要，失败返回 Err（上下文与消息记录保持原样）
    Immediate,
    /// 超窗恢复：填账 → 就地压缩；没压成不报错，返回 false
    Recover,
}

/// 上下文管理器的配置：压缩线、保留尾部、压不动上限与环境层开关。
/// 形状在内核（热重载要经口推给它），实现在产品；配置文件的形状在 wem-protocol
/// 的 settings，daemon 翻译成这一份。出生时随工厂给，运行中经 reconfigure 换
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ContextManagerConfig {
    /// 压缩线：用量达到预算的这个比例就压缩——先机械压缩（瞬时），
    /// 仍超线再在后台起摘要，执行不停，下一个 step 边界接上
    pub compact_threshold: f32,

    /// 压缩保留尾部消息数（保证当前任务上下文完整）
    pub compact_keep_tail: usize,
    /// 压不动上限：连续 N 次压缩后用量仍超压缩线 → 警告并停止自动压缩
    pub compact_max_retries: usize,

    /// 环境层开关（子 agent 精简策略：关闭后不注入环境快照与更新）
    pub include_environment: bool,
}

impl Default for ContextManagerConfig {
    fn default() -> Self {
        Self {
            compact_threshold: 0.85,
            compact_keep_tail: 4,
            compact_max_retries: 2,
            include_environment: true,
        }
    }
}

#[async_trait::async_trait]
pub trait ContextManager: Send + Sync {
    // ─── 账 ─────────────────────────────────────────────────────────

    /// 追加消息（用户输入 / 工具结果 / 助手回复）。
    /// 写日志由调用方经记录器完成（消息记录唯一写路径），本方法只动内存上下文
    async fn append(&self, messages: Vec<AgentMessage>);
    /// 恢复 / 回退时整表替换（effective_messages 的重放产物喂进来）
    async fn replace_all(&self, messages: Vec<AgentMessage>);
    /// 有效消息列表（消息全程带来源）。fork 转交前由调用方经
    /// sanitize_transferred_messages 修复配对，管理器不替它做
    async fn messages(&self) -> Vec<AgentMessage>;
    /// 账上的标签查询：当前有效消息里带这一类标签（key 给了就再按 key 筛）的
    /// 那些，按有效消息的位置升序。只扫有效消息，不建索引、不克隆整份历史：
    /// 被折叠、摘要顶替、回退撤掉的消息连同标签一起消失，「模型看过什么」只来自
    /// 这里。工具执行前的快照（ContextFacts）从它取
    async fn tagged(&self, kind: Option<&str>, key: Option<&str>) -> Vec<TaggedMessage>;
    /// 对话清空（/clear）：内存上下文、计量、压缩状态、待注入队列一起归零。
    /// 环境基线是会话属性，不清
    async fn clear(&self);

    // ─── 组装 ───────────────────────────────────────────────────────

    /// 一步的组装：Step 模式应用就绪压缩、做预算兜底、准备环境与工具，永远不带
    /// 超限上下文去调 Provider；Preview 模式只读地算同一份（不压缩、不动环境基线、
    /// 不调模型）。两种模式都交回一份报告（占了多少、由哪些段组成、警告）；
    /// 要发出去的上下文只有 Step 必有，Preview 可以没有
    async fn assemble(&self, req: AssembleRequest, mode: AssemblyMode)
    -> Result<Assembled, String>;

    // ─── 维护 ───────────────────────────────────────────────────────

    /// 按模式压缩。返回是否已压成：Background 起了后台任务时为 false，结果到下一个
    /// step 边界才应用；Immediate 失败返回 Err，原因展示给用户
    async fn compact(&self, mode: CompactMode, run_api: Arc<dyn ModelApi>) -> Result<bool, String>;
    /// 热重载推配置：压缩线、保留尾部、压不动上限、环境层开关换成新的一份。
    /// 线换了，在途与待应用的压缩结果是按旧线压的，实现作废它们
    async fn reconfigure(&self, config: ContextManagerConfig);

    /// 换模型之后、下一个 step 之前，新窗口的额度先推进来：压缩线与报告的分母立刻
    /// 按它算，不等下一次组装（组装时额度仍随请求进来，两边是同一个数）
    async fn set_budget(&self, context_budget_tokens: u32);

    /// 计量校准：provider 返回真实 usage 时对账（估算漂移纠正）。
    /// 调用方必须先过滤空回报（model::vocabulary::has_any）
    async fn record_usage(&self, usage: Usage);

    // ─── 查询 ───────────────────────────────────────────────────────

    /// 此刻的报告：账对外的唯一出口（占用、分段、压缩历史、警告都从这里取）。
    /// 最近一次 Step 组装之后状态没变过就给那一份的克隆；变过（追加、折叠、校准、
    /// 换额度、换配置）就按预览口径现算一份 step 为 None 的报告，不改基线、不调模型
    async fn report(&self) -> ContextReport;
}

/// 一次出生给上下文管理器的输入：内核知道的全部事实。
/// 配置不在这里：它随工厂给（装配方在造工厂时就定了），运行中经 reconfigure 换
pub struct ContextManagerInit {
    /// 初始有效消息（恢复或 fork 带来的重放产物）
    pub initial_context: Vec<AgentMessage>,
    /// 作用域级生命周期令牌：后台维护任务（后台压缩）挂它，销毁作用域时取消。
    /// 与轮级取消令牌分工——轮级 abort 不取消维护任务
    pub scope_cancel: CancellationToken,
}

/// 出生时内核从组件集里交出的共享句柄。
/// 记录器就是组件集里的那一个：消息记录只有这一条写路径，由结构保证，
/// 不靠装配方记得给管理器和组件集传同一个实例
pub struct ContextShared {
    pub recorder: Arc<dyn RunRecorder>,
}

/// 上下文管理器的出生工厂：装配方把自己的实现交进来（ComponentSet.context）。
/// 每个 agent 出生都经它造一个新的（fork 也是一次出生）——状态各自独立，不共享
pub trait ContextManagerFactory: Send + Sync {
    fn create(&self, init: ContextManagerInit, shared: ContextShared) -> ContextHandle;
}
