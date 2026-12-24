//! 入线投影：线上对象 → 内核对象。两边定义的分工见 mod.rs。
//!
//! 一条 RPC 带进来的词是接口形状（wem-protocol），内核只收自己那套。这一份是
//! 唯一的翻译处：线上多一个变体、一个字段时，这里先编译不过，逼着决定内核要不要
//! 跟着变。出线方向在 outbound/。
//!
//! 文件按进来的东西分：session 会话创建、投递、审批、提问回执与用户上下文；
//! knowledge 知识库的块操作。

mod knowledge;
mod session;

pub(crate) use knowledge::{block_change, block_node, doc_tree, position};
pub(crate) use session::{
    agent_record, approval_decision, delivery_timing, question_reply, thinking_level, user_context,
};
