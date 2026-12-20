//! 编辑快照——撤销的数据层（存「本轮起点」的原文）。
//!
//! 接口与实现同住业务：apply_patch / write_file 持有这里的 Arc（注册时注入），
//! 实现按 (scope_id, agent_id) 记每个 agent 本轮的开点与已存文件；一轮收尾时
//! 由记录实现（RunRecorder::run_ended 一路）close_point 关掉，下一轮的首次
//! 编辑重新开。

use std::path::Path;

pub(crate) trait EditSnapshotStore: Send + Sync {
    /// 开一个快照点（本轮该 agent 首次编辑时；已开则复用当前点）。
    /// None = 开不了，本轮编辑不存快照
    fn open_point(&self, scope_id: &str, agent_id: &str) -> Option<String>;

    /// 把一份原文存进当前点；同一点里同一文件只存一次由实现去重。
    /// 没有开着的点时静默跳过——快照是安全带，不能阻塞编辑本身
    fn save_file(&self, scope_id: &str, agent_id: &str, path: &Path) -> bool;

    /// 一轮收尾：关掉该 agent 在该会话的当前点，下一轮的首次编辑重新开
    fn close_point(&self, scope_id: &str, agent_id: &str);
}
