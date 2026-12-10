//! App 根状态机：App 本体、运行阶段（AppPhase）与占着输入的模态（Modal）在 state，
//! 与 daemon 的连接在 agent_comm，环境快照（model / git / token 用量）在 env，
//! 运行态「为何在等」的判据在 stall（静默够久才说话）。

pub mod agent_comm;
pub mod env;
mod stall;
mod state;

pub use agent_comm::{AgentComm, PendingPermissionCtx};
pub use env::EnvInfo;
pub use state::{App, AppPhase, Modal};
