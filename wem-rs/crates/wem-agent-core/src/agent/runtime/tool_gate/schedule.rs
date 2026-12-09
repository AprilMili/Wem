//! 排程 —— 一批调用怎么分组：同批内声明同一路径的那些按声明顺序串成链。

use crate::agent::runtime::tool_batch::PendingToolCall;
use crate::agent::tools::AgentToolSet;

use super::ClearedCall;
use super::ToolGate;
use super::judge::Scheduled;

/// 两条调用是否声明了同一个路径。同批里相交的那些按声明顺序串行（见
/// run_parallel）：后一条的写不能把前一条的改动盖掉，读也要看得见先前的写
pub(super) fn shares_a_path(a: &ClearedCall<'_>, b: &ClearedCall<'_>) -> bool {
    a.footprint
        .paths
        .iter()
        .any(|path| b.footprint.paths.contains(path))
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
