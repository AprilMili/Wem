//! 会话：它的摘要、完整快照、名下的执行单元，以及创建它的请求。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::config::ThinkingSourceView;
use super::run::QueuedInputView;
use super::snapshot::AgentSnapshotView;
use crate::settings::ThinkingLevelConfig;

/// 历史会话摘要（列表 / 恢复用）
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
    pub updated_at: String,
    #[ts(type = "number")]
    pub message_count: u64,
    /// 文件夹路径（None = 全局 session）
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

/// Session 元数据订阅的变化通知。
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct SessionMetadataNotification {
    pub session_id: String,
    pub roster: SessionRosterView,
    pub queued_inputs: Vec<QueuedInputView>,
}

/// sessions.list 的返回：会话摘要清单。
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct SessionListView {
    pub sessions: Vec<SessionSummary>,
}

/// sessions.create 的返回：新建会话的 id。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct CreatedSession {
    pub session_id: String,
}

/// session.search 的返回：命中的消息正文，按时间顺序。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSearchView {
    pub hits: Vec<String>,
}

/// agent.error 通知的参数。
///
/// session.send 的 rpc 已经回了 ok，启动失败（忙、重复请求、写对话记录失败）
/// 与实时事件流落后都走这条通知；不消费它的客户端会永远停在「正在生成」。
/// 一条连接只订一个会话，但把 session_id 带上，收通知的一侧不必记上下文。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AgentErrorNotification {
    pub session_id: String,
    /// 给人看的一句话
    pub error: String,
}

/// 会话的完整读模型：内容、成员、队列和等待用户处理的交互。
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct SessionSnapshot {
    pub session_id: String,
    pub folder: Option<String>,
    pub roster: SessionRosterView,
    pub queued_inputs: Vec<QueuedInputView>,
    pub main_agent: AgentSnapshotView,
}

/// 创建会话的请求（客户端发给服务端）。可选字段分两家：model / temperature / thinking /
/// enabled_sources / global 是会话级设置，运行中可改；system_prompt / folder / allowed_tools
/// 是出生事实，出生时定下、之后不改。两边都覆盖服务端的缺省
#[derive(Debug, Clone, Default, Serialize, Deserialize, TS)]
pub struct CreateSessionRequest {
    pub model: Option<String>,
    pub temperature: Option<f32>,
    pub system_prompt: Option<String>,
    /// 会话归属的文件夹（绝对路径；None = 不归属任何文件夹，也就是全局助手）
    pub folder: Option<String>,
    pub allowed_tools: Option<Vec<String>>,
    /// true = 全局助手会话（folder 归 NULL；working_dir 由 daemon 填
    /// ~/.wem/workspace，请求方不用传）
    #[serde(default)]
    pub global: Option<bool>,
    /// 会话级思考档位；缺失 = 跟随（模型 > 端点 > 全局）。模型不支持的档会被夹到
    /// 最近的可用档，夹过的事实进名册与自检
    #[serde(default)]
    pub thinking: Option<ThinkingLevelConfig>,
    /// 创建时显式启用的可选来源
    #[serde(default)]
    pub enabled_sources: Option<Vec<String>>,
}

/// 一条执行单元此刻的状态。**客户端按它分支**，穷尽 match——不再靠读一个给人看的
/// 字串来猜（以前 agent 行写 AgentRunState 的小写名加 `hibernated` / `cancelling`，
/// 任务行写 `done (exit 0)` / `timed out` 这类带尾巴的标签，各端各写一份 includes）。
///
/// agent 行与任务行共用这一栏：同一个问题「这一行现在怎么样」。两套来源里的同义词
/// 并成一档——agent 的 settled 与任务的 done 都是「结束了」，error 与 failed 都是
/// 「失败了」，cancelling 与 releasing 都是「正在收尾」，界面本来也画同一个字。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum RosterStatus {
    Idle,
    Running,
    WaitingForUser,
    /// 在途的取消或释放：一轮正要结束
    Cancelling,
    /// 运行时已释放，这一行还在（界面不展示）
    Hibernated,
    /// 结束了：agent 的一轮落定，或任务正常跑完
    Done,
    /// 失败了：agent 报错，或任务非正常退出
    Failed,
    Cancelled,
    TimedOut,
}

/// 装配自检发现的一档：Error = 跑不起来；Warning = 跑得起来，第一次用到那一块才会碰壁
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum ReadinessLevelView {
    Error,
    Warning,
}

/// 装配自检的一条发现（装配完现算，不落库）
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ReadinessFindingView {
    pub level: ReadinessLevelView,
    /// 给人看的一句话，点名到具体端点 / 环境变量 / 目录
    pub message: String,
}

/// 单个执行单元的登记条目（主 agent / Sub agent / 后台 bash 通用）
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct RosterEntryView {
    pub id: String,
    /// 拥有这条记录的 agent；主/子 agent 行是自身，任务行是发起者
    #[serde(default)]
    pub agent_id: Option<String>,
    /// 用户可见的名字（子 agent 由主 agent 派发时命名；主 agent / 后台任务为空）。
    /// 展示优先用它，空则回退 summary。旧客户端缺省为空
    #[serde(default)]
    pub name: String,
    /// 用户可见摘要（Sub = 任务摘要；bash = 命令串）。主 agent 留空——它的状态在
    /// `status` 里
    pub summary: String,
    /// 这一行此刻的状态
    pub status: RosterStatus,
    /// agent 行实际生效的模型名（空串落全局默认已在内核收敛，客户端拿到的
    /// 就是真实模型名）。任务行留空——后台命令不跑模型
    #[serde(default)]
    pub model: String,
    /// 这一行实际生效的思考档位与它的来源（主 / 子 agent 行）。任务行不跑模型：
    /// 记 off，可选档只有 off
    #[serde(default)]
    pub thinking: ThinkingLevelConfig,
    #[serde(default)]
    pub thinking_source: ThinkingSourceView,
    /// 当前模型能选的档：关闭恒在，加上模型声明支持的思考档
    #[serde(default)]
    pub thinking_levels: Vec<ThinkingLevelConfig>,
    /// 该 agent 名下仍在跑的后台任务数。「空闲」与「空闲但还在等后台任务」
    /// 是两种状态：后者不该被休眠掉，界面上也该看得出来。
    /// 只用一个计数表达，不再造第二个状态字段——语义交给读取方
    #[serde(default)]
    pub running_tasks: u32,
    /// 任务起跑的 RFC3339 时间（任务行有；主/子 agent 行没有）
    #[serde(default)]
    pub started_at: Option<String>,
    /// 终态时间（任务行进了终态才有；没进终态或不是任务行就是 None）
    #[serde(default)]
    pub finished_at: Option<String>,
    /// 命令任务的退出码（终态且取得到才有；被信号杀死、非命令任务都是 None）。
    /// 客户端算耗时读这两个时间戳，不要在渲染端用本机时钟量
    #[serde(default)]
    pub exit_code: Option<i32>,
    /// 装配自检的发现（空 = 都过了）。只有主 / 子 agent 行会填，任务行恒空
    #[serde(default)]
    pub readiness: Vec<ReadinessFindingView>,
}

/// 会话名下执行单元的一览（进程表视图；客户端执行单元条的数据源）。
/// 主 agent 与 Sub 由内核内存侧产出，后台 bash 由登记表补齐
#[derive(Debug, Clone, Serialize, Deserialize, TS)]
pub struct SessionRosterView {
    pub main_agent: RosterEntryView,
    /// fork 出生 / 派发出生的 Sub agent
    pub sub_agents: Vec<RosterEntryView>,
    /// 后台 bash（登记表行投影）
    /// 会话的长任务（后台命令；子 agent 在 sub_agents）
    pub tasks: Vec<RosterEntryView>,
}

#[cfg(test)]
mod tests {
    use super::{ReadinessLevelView, RosterEntryView};

    /// 自检档位的线上名是 snake_case 的 error / warning（文档示例与前端都按它分支）
    #[test]
    fn readiness_levels_are_wire_named_error_and_warning() {
        for (level, wire) in [
            (ReadinessLevelView::Error, "error"),
            (ReadinessLevelView::Warning, "warning"),
        ] {
            assert_eq!(
                serde_json::to_value(level).unwrap(),
                serde_json::json!(wire)
            );
        }
    }

    /// 旧 daemon 的名册行没有 readiness 这个键：读成空数组（都过了），不当成缺字段整条丢
    #[test]
    fn a_roster_row_without_readiness_reads_as_clean() {
        let row: RosterEntryView = serde_json::from_value(serde_json::json!({
            "id": "main",
            "summary": "",
            "status": "idle",
        }))
        .expect("缺省字段走 serde default");
        assert!(row.readiness.is_empty());
        assert_eq!(row.agent_id, None);
        assert_eq!(row.thinking, crate::settings::ThinkingLevelConfig::Off);
    }
}
