//! 它们不属于任何一层：内核记历史、三家报文投影、客户端投影都用同一套形状。
//! 加一种内容块只动这里，报文层与内核自动跟上（各自编译期提示漏处理）

pub mod content;
pub mod model_message;
pub mod role;
pub mod tag;
pub mod usage;

pub use content::{ContentBlock, ToolArtifactRef};
pub use model_message::ModelMessage;
pub use role::Role;
pub use tag::{ARTIFACT_SEEN, FILE_SEEN, Tag};
pub use usage::{Usage, from_anthropic_parts, has_any};
