//! 装配层：把一份 agent 配置装成一个能跑的 AgentRuntime，带默认值。
//!
//! core 只认 RuntimeDeps，不认识配置与产品；这一层站在两者之间，做三件事：
//! - 文档叠加在调用方：harness 预设叠到主 agent 的配置上（harness::apply_to），
//!   定稿的 AgentConfig 才交进来；
//! - 校验也在调用方、在 create_agent 之前（模型注册没有、工具是不是子集、预算有没有超）；
//! - 实现在这里按名字取：压缩策略按配置里的名字取实现，取不到退回默认并留痕；
//!   压缩模型接口不在这里定格——快照里造好，上下文管理器每次触发时读。
//!
//! 两类调用方走同一个入口：产品的 SessionRegistry 给它数据库记录器与自己的事件流；
//! 没有产品的调用方用 AssemblyEnv::standalone 配齐默认值。独立使用的最短样子（示意）：
//!
//! ```ignore
//! let settings = RuntimeConfig::from_settings(&agent_settings, &DefaultPrompt)?;
//! let mut env = AssemblyEnv::standalone(settings, Arc::new(ToolRegistry::new()));
//! let runtime = create_agent(&config, AgentIdentity { id: "main".into(), .. }, &env);
//! AgentRuntime::deliver(&runtime, "scope", Delivery { input, wake: true, .. }).await?;
//! ```

pub mod create_agent;
pub mod defaults;
pub mod env;
pub mod recorders;

pub use create_agent::{AgentIdentity, create_agent};
pub use env::AssemblyEnv;
pub use recorders::{HistoryLine, JsonlRecorder, load_initial_context};
