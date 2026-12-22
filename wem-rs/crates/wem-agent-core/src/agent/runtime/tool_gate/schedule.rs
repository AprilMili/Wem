//! 排程 —— 一批调用怎么分组：同批内声明同一路径的那些按声明顺序串成链。

use crate::agent::runtime::tool_batch::PendingToolCall;
use crate::agent::tools::AgentToolSet;

use super::gate::ToolGate;
use super::judge::Scheduled;
use super::outcome::ToolFootprint;

/// 两条调用的路径面是否相交。同批里相交的那些按声明顺序串行（见 run_calls）：
/// 后一条的写不能把前一条的改动盖掉，读也要看得见先前的写。要不要审批与这条
/// 规则无关——审批调用同样占链上的一个位置
pub(super) fn shares_a_path(a: &ToolFootprint, b: &ToolFootprint) -> bool {
    a.paths.iter().any(|path| b.paths.contains(path))
}
impl ToolGate {
    pub(super) async fn schedule_calls<'a>(
        &self,
        tool_calls: &'a [PendingToolCall],
        scope_id: &str,
        tool_set: &'a AgentToolSet,
        working_dir: &std::path::Path,
    ) -> Vec<Scheduled<'a>> {
        let (mut scheduled, candidates) = self.judge_calls(tool_calls, tool_set, working_dir).await;
        self.apply_pre_hooks(candidates, scope_id, working_dir, &mut scheduled)
            .await;
        scheduled
    }
}
