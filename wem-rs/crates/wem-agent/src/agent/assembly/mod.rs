//! 装配层：把出生事实装成一个能跑的 Agent，带默认值。
//!
//! 内核的 Agent::assemble 是唯一的装配方法（只认组件集与出生档案）；这一层站在
//! 产品与内核之间，做三件事：
//! - 出生名单的在册校验在 birth_lists（产品子 agent 另加「拿得到」的判据，在 sessions 的
//!   birth_check）；
//! - 装配自检在 readiness：模型解不解得出来、凭据拿不拿得到、思考档有没有被夹、
//!   工作目录在不在、工具来源刚才有没有连上，连同发现的形状与留痕。独立使用的出生点
//!   （AgentBuilder）拿这两样拼自己的出生检查；产品的主/子 agent 走 sessions 的
//!   birth_check（它把这两样与角色、预设合在一起查），Error 拒、Warning 留痕；
//! - 独立使用的配方：standalone 给默认组件集（自己控制每一步，再直接构造
//!   AgentProfile 调 Agent::assemble），AgentBuilder 把最常见的几项收成链式写法。
//!
//! 两类调用方：产品的 SessionRegistry 与子 agent 池在各自的出生点构造 AgentProfile、
//! 调 Agent::assemble；没有产品的调用方用 AgentBuilder 或 standalone。独立使用的最短
//! 样子（可运行的在 examples/hello.rs）：
//!
//! ```ignore
//! let data_root = std::env::current_dir()?;
//! let agent = AgentBuilder::new("glm-4.6").endpoint(endpoint).tools(["read_file"]).build(&data_root)?;
//! let reply = agent.prompt("用一句话介绍你自己").await?;
//! ```

pub mod birth_lists;
pub mod builder;
pub mod readiness;
pub mod standalone;

pub use birth_lists::check_registered;
pub use builder::AgentBuilder;
pub use readiness::{Finding, Level, birth_refusal, readiness, warn_findings};
pub use standalone::{standalone, standalone_catalog, standalone_components};
