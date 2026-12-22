//! 装配层：把一份 agent 配置装成一个能跑的 Agent，带默认值。
//!
//! 内核的 Agent::assemble 是唯一的装配方法（只认组件集与出生档案）；这一层站在配置
//! 与内核之间，做三件事：
//! - 配置叠加在调用方：harness 预设叠到主 agent 的配置上（sessions::harness::apply_to），
//!   定稿的 AgentConfig 才交进来；
//! - 校验也在调用方、在 create_agent 之前（模型注册没有、工具是不是子集、预算有没有超）；
//! - 产品的配方在这里：create_agent 把配置与出生事实翻成出生档案，压缩策略按名字取实现；
//!   独立使用的默认组件集在 standalone（自己控制每一步），常见几项的链式写法在 AgentBuilder。
//! - 装完自检在 readiness：模型解不解得出来、凭据拿不拿得到、思考档有没有被夹、
//!   工作目录在不在、工具来源刚才有没有连上。装配点留一条 warn，roster 行带同一份发现
//!
//! 两类调用方：产品的 SessionRegistry 与子 agent 池造齐组件集后调 create_agent；没有产品
//! 的调用方用 AgentBuilder 或 standalone。独立使用的最短样子（可运行的在 examples/hello.rs）：
//!
//! ```ignore
//! let data_root = std::env::current_dir()?;
//! let agent = AgentBuilder::new("glm-4.6").endpoint(endpoint).tools(["read_file"]).build(&data_root)?;
//! let reply = agent.prompt("用一句话介绍你自己").await?;
//! ```

pub mod builder;
pub mod create_agent;
pub mod readiness;
pub mod standalone;

pub use builder::AgentBuilder;
pub use create_agent::{AgentIdentity, create_agent};
pub use readiness::{Finding, Level, readiness, warn_findings};
pub use standalone::standalone;
