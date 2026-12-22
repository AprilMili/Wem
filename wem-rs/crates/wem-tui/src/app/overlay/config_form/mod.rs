//! /config 配置表单状态（模块入口）：列表 → provider / MCP server 编辑 → 选择
//!
//! 对齐 Cherry Studio 的配置流：先配 provider（连接），再从服务商拉取模型
//! 列表（拉取成功 = 地址和 key 都对，兼作连接测试），最后选定默认模型。
//! provider 之后是 MCP server 一节：增删改与「这个 server 为什么连不上」都在
//! 同一张表单里，保存即热重载。
//!
//! 交互模型（对标 Claude Code 的终端表单习惯）：
//! - 列表页：默认模型行 + provider 列表 + MCP server 列表 + 「＋ 新增 MCP
//!   server」一路 ↑↓ 导航；Enter 按行类型分发（默认模型行 → 选模型层，
//!   provider 行 / MCP 行 → 各自的编辑页，新增行 → 选形态层）；a 新增（按
//!   光标所在节）、d 删整段（不可撤销，按两下才真删）、s 或 Ctrl+S 保存
//! - 编辑页：↑↓ 选字段；文本字段 Enter 进编辑态（←→ Home End 移动光标、字符
//!   插在光标处、Backspace / Delete 删两侧、Ctrl+U 清空，都按字符走、中文不劈半；
//!   Enter 确认 / Esc 取消）；协议用 ←→ 切换；模型行 Enter 改名、空格切
//!   视觉开关、d 删除；r 从服务商拉取模型（进拉取结果层）；Esc 回列表
//! - MCP 编辑页（McpEdit）：字段顺序由 mcp_fields 按形态展开，文本字段同
//!   编辑页；形态用 ←→ 切换、a 在当前列表尾部加一行（与「＋ 添加」行同一
//!   个动作）、d 删当前列表行、s 或 Ctrl+S 保存
//! - 拉取结果层（PickModel）：远端模型列表，Enter 添加进表单（可连续加），
//!   Esc 回编辑页
//! - 形态层（PickMcpShape）：新增 MCP server 先选 stdio / HTTP，Enter 定下
//!   形态并直接进编辑页
//! - 默认模型层（PickDefault）：全部已配模型中选一个，Enter 选定回列表
//!
//! 有未保存改动时（dirty），三张配置页底行常驻一行「未保存 · 按 s 保存」：
//! 保存回执会被下一次操作清掉，而「还没存」这件事一直成立（填完直接 Esc
//! 走人的用户，只有这一行还在提醒他）

mod endpoint_form;
mod form_state;
mod json;
mod keys;
mod mcp_form;
mod requests;

pub use endpoint_form::{EndpointForm, FieldRow, ModelForm, protocols};
pub use form_state::{ConfigFormState, ConfigStage, ListRow, ValidationError};
pub use json::{from_json, to_json};
pub use mcp_form::{McpField, McpList, McpServerForm, McpShape, mcp_fields, mcp_list_label};
