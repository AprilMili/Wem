//! 压缩：超线之后怎么缩。
//!
//! 阈值只在 decide 里用：它回答「这一步压不压、怎么压」（压缩线、热区、窗口
//! 一半、压缩范围、机械还是摘要），管线只按返回值执行。background 把摘要挪到
//! 执行之外跑，等 Step 边界应用。判据只有一套：不按名注册、不在配置里选。
//! 压缩线、热区、窗口一半与范围的算法在内核（wem_agent_core::agent::context），
//! 这里只有读策略的判据、机械折叠的文案编排、调模型的摘要与后台任务。

pub(super) mod background;
pub(super) mod compact;
pub(super) mod decide;
pub(super) mod masking;
