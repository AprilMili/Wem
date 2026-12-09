//! 挂起交互槽 —— 同一时刻只挂一个审批或提问。
//!
//! 置位/复位与「槽被占」的判断收在这里；`suspend` 原语与业务侧的答复路径都经它，
//! 不直接摸字段

use super::agent::PendingInteraction;

#[derive(Default)]
pub struct InteractionSlot(Option<PendingInteraction>);

impl InteractionSlot {
    /// 占槽：已占则返回 `None`（调用方按冲突处理），否则把交互挂上去
    pub fn claim(&mut self, interaction: PendingInteraction) -> Option<()> {
        if self.0.is_some() {
            return None;
        }
        self.0 = Some(interaction);
        Some(())
    }

    /// 清槽并交出挂着的交互（答复路径、收尾复位用）
    pub fn release(&mut self) -> Option<PendingInteraction> {
        self.0.take()
    }

    pub fn is_pending(&self) -> bool {
        self.0.is_some()
    }

    /// 只读看当前挂着什么（界面投影用）
    pub fn view(&self) -> Option<&PendingInteraction> {
        self.0.as_ref()
    }
}
