//! /config 表单的状态机：分层（列表 → 编辑 / MCP 编辑 / 选择）、行内编辑位、
//! 校验与字段写入。纯状态操作——按键语义在 keys，渲染在 ui。

use std::collections::HashMap;
use std::time::Instant;

use crate::app::input::EditBuffer;

use super::endpoint_form::{EndpointForm, FieldRow};
use super::mcp_form::{McpField, McpList, McpServerForm, masked_row_key, mcp_fields};

/// 校验失败落在哪一行：保存被拦时按它把光标跳过去，而不是只弹一句「缺关键字段」
#[derive(Debug, Clone, PartialEq)]
pub struct ValidationError {
    pub message: String,
    pub list_row: ListRow,
    pub field: FieldRow,
}

/// 列表页的导航行。「默认模型」是列表第一项——选默认模型和配 provider
/// 同级（最终使用的正是一个具体模型），一路 ↑↓，Enter 按行类型分发
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListRow {
    DefaultModel,
    Provider(usize),
    Mcp(usize),
    /// MCP 节的「＋ 新增 MCP server」行。还没有 server 时它是这一节唯一的
    /// 落点——没有行可站，新增动作就无从作用（a 按所在节分发）
    AddMcp,
}

impl ListRow {
    pub(super) fn next(self, provider_count: usize, mcp_count: usize) -> Self {
        match self {
            Self::DefaultModel if provider_count > 0 => Self::Provider(0),
            Self::DefaultModel if mcp_count > 0 => Self::Mcp(0),
            Self::DefaultModel => Self::AddMcp,
            Self::Provider(i) if i + 1 < provider_count => Self::Provider(i + 1),
            Self::Provider(_) if mcp_count > 0 => Self::Mcp(0),
            Self::Provider(_) => Self::AddMcp,
            Self::Mcp(i) if i + 1 < mcp_count => Self::Mcp(i + 1),
            Self::Mcp(_) | Self::AddMcp => Self::AddMcp,
        }
    }

    pub(super) fn prev(self, provider_count: usize, mcp_count: usize) -> Self {
        match self {
            Self::DefaultModel => Self::DefaultModel,
            Self::Provider(0) => Self::DefaultModel,
            Self::Provider(i) => Self::Provider(i - 1),
            Self::Mcp(0) if provider_count > 0 => Self::Provider(provider_count - 1),
            Self::Mcp(0) => Self::DefaultModel,
            Self::Mcp(i) => Self::Mcp(i - 1),
            Self::AddMcp if mcp_count > 0 => Self::Mcp(mcp_count - 1),
            Self::AddMcp if provider_count > 0 => Self::Provider(provider_count - 1),
            Self::AddMcp => Self::DefaultModel,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigStage {
    /// provider 列表（含顶部默认模型行）
    List,
    /// 单个 provider 的字段编辑
    Edit,
    /// 单个 MCP server 的字段编辑
    McpEdit,
    /// 远端模型列表（编辑页 r 拉取的结果；Enter 添加进表单）
    PickModel,
    /// 新增 MCP server 前的形态选择（Enter 定下形态并进编辑页）
    PickMcpShape,
    /// 默认模型选择（全部已配模型中选一个）
    PickDefault,
}

/// 列表页整段删除的确认窗口：第一次 d 只把这一行变成「再按 d 确认删除」，
/// 窗口内第二击才真删。3 秒同退出武装窗口（QUIT_ARM_WINDOW）的量级——够跟
/// 上手速，又不至于让几秒前的一次误触仍然生效
pub(super) const DELETE_ARM_WINDOW: std::time::Duration = std::time::Duration::from_secs(3);

pub struct ConfigFormState {
    pub stage: ConfigStage,
    pub endpoints: Vec<EndpointForm>,
    pub mcp_servers: Vec<McpServerForm>,
    /// MCP 失败原因（server 名 → daemon 给的原因）。agent.mcp.status 只列没
    /// 连上的 server——「没有」不等于「原因为空」
    pub mcp_failures: HashMap<String, String>,
    pub model: String,
    /// 列表页选中行
    pub list_row: ListRow,
    /// 编辑页当前字段
    pub field: FieldRow,
    /// MCP 编辑页当前字段（与 field 按 stage 二者其一有效）
    pub mcp_field: McpField,
    /// 行内编辑位（Some = 编辑态；None = 字段导航态）：光标在缓冲里，←→ Home End
    /// 能走进文本中间，Backspace / Delete 删光标两侧的字符
    pub editing: Option<EditBuffer>,
    /// 选择层（PickModel/PickDefault）的候选与选中索引
    pub pick_items: Vec<String>,
    pub pick_selected: usize,
    /// 选择层的过滤词（字符输入过滤候选；空 = 全部）
    pub pick_filter: String,
    /// 保存反馈（成功/失败消息，下一次操作清除）
    pub message: Option<String>,
    /// 有未保存改动（编辑/增删后置位，保存成功清零；据此做退出二次确认）
    pub dirty: bool,
    /// 退出确认已解锁（有未保存改动时第二次 Esc 才真退出）
    pub exit_armed: bool,
    /// 列表页整段删除的武装时刻（第一次 d 记下，窗口内第二击才真删）。
    /// 只存时刻不存布尔：过期与否在判断时现算，不需要定时器去清
    pub(super) delete_armed_at: Option<Instant>,
}

impl ConfigFormState {
    pub fn new() -> Self {
        Self {
            stage: ConfigStage::List,
            endpoints: Vec::new(),
            mcp_servers: Vec::new(),
            mcp_failures: HashMap::new(),
            model: String::new(),
            list_row: ListRow::DefaultModel,
            field: FieldRow::Id,
            mcp_field: McpField::Name,
            editing: None,
            pick_items: Vec::new(),
            pick_selected: 0,
            pick_filter: String::new(),
            message: None,
            dirty: false,
            exit_armed: false,
            delete_armed_at: None,
        }
    }

    /// 全部模型候选（默认模型选择层的范围）：写成协议要的选择串
    /// <端点>/<模型>——裸模型名装配时认不出来（「不认识的路由/端点」）
    pub fn all_models(&self) -> Vec<String> {
        self.endpoints
            .iter()
            .filter(|p| !p.id.trim().is_empty())
            .flat_map(|p| {
                p.models
                    .iter()
                    .filter(|m| !m.id.trim().is_empty())
                    .map(|m| format!("{}/{}", p.id.trim(), m.id.trim()))
            })
            .collect()
    }

    /// 列表页的「再按 d 确认删除」是否仍然有效。判据只看时刻：窗口过了即使
    /// 没按键也为假，行上的那句提示随之消失
    pub fn delete_confirm_live(&self) -> bool {
        self.delete_armed_at
            .is_some_and(|at| at.elapsed() < DELETE_ARM_WINDOW)
    }

    /// 选择层过滤后的候选（子串匹配，大小写不敏感；filter 空 = 全部）
    pub fn filtered_pick_items(&self) -> Vec<&str> {
        let needle = self.pick_filter.to_lowercase();
        self.pick_items
            .iter()
            .filter(|m| crate::app::overlay::fuzzy_contains(m, &needle))
            .map(String::as_str)
            .collect()
    }

    /// 保存前本地校验：返回 Some(人话错误) = 有必填字段没填好，不发请求
    /// （省得打到服务端再弹一个笼统的参数错误）
    pub fn validate(&self) -> Result<(), ValidationError> {
        for (i, p) in self.endpoints.iter().enumerate() {
            let which = if p.name.is_empty() {
                format!("#{}", i + 1)
            } else {
                format!("{}（#{}）", p.name, i + 1)
            };
            if p.id.trim().is_empty() {
                return Err(ValidationError {
                    message: format!("provider {which} 的标识（id）为空"),
                    list_row: ListRow::Provider(i),
                    field: FieldRow::Id,
                });
            }
            if p.base_url.trim().is_empty() {
                return Err(ValidationError {
                    message: format!("provider {which} 的接口地址为空"),
                    list_row: ListRow::Provider(i),
                    field: FieldRow::BaseUrl,
                });
            }
            // 能力必填：装配时按模型点名报错（context_window / max_output 为 0
            // 就是「没声明」）——这里提前拦，并把光标指到那一行
            for (j, m) in p.models.iter().enumerate() {
                if m.id.trim().is_empty() {
                    return Err(ValidationError {
                        message: format!("provider {which} 第 {} 个模型没写 id", j + 1),
                        list_row: ListRow::Provider(i),
                        field: FieldRow::Model(j),
                    });
                }
                if m.context_window == 0 {
                    return Err(ValidationError {
                        message: format!(
                            "模型 '{}'（端点 '{which}'）的能力声明缺项：context_window",
                            m.id
                        ),
                        list_row: ListRow::Provider(i),
                        field: FieldRow::ModelCtx(j),
                    });
                }
                if m.max_output == 0 {
                    return Err(ValidationError {
                        message: format!(
                            "模型 '{}'（端点 '{which}'）的能力声明缺项：max_output",
                            m.id
                        ),
                        list_row: ListRow::Provider(i),
                        field: FieldRow::ModelMaxOut(j),
                    });
                }
                if let Err(e) = m.cost() {
                    return Err(ValidationError {
                        message: e,
                        list_row: ListRow::Provider(i),
                        field: FieldRow::ModelCost(j),
                    });
                }
                if let Err(e) = m.levels() {
                    return Err(ValidationError {
                        message: e,
                        list_row: ListRow::Provider(i),
                        field: FieldRow::ModelLevels(j),
                    });
                }
                if let Err(e) = m.tool_update() {
                    return Err(ValidationError {
                        message: e,
                        list_row: ListRow::Provider(i),
                        field: FieldRow::ModelToolUpdates(j),
                    });
                }
                if m.tool_update().expect("上面已校验")
                    == wem_protocol::settings::ToolUpdateConfig::AdditionOnly
                    && p.protocol != "responses"
                {
                    return Err(ValidationError {
                        message: format!(
                            "模型 '{}'（端点 '{which}'）声明了 tool_updates = addition_only，但协议 '{}' 不支持：只支持 responses",
                            m.id, p.protocol
                        ),
                        list_row: ListRow::Provider(i),
                        field: FieldRow::ModelToolUpdates(j),
                    });
                }
            }
        }
        // 默认模型是选择串 <端点>/<模型>：写了就必须指向一个存在的模型
        if !self.model.trim().is_empty() && !self.all_models().iter().any(|m| m == &self.model) {
            return Err(ValidationError {
                message: format!(
                    "默认模型 '{}' 不是有效的选择串（应为 <端点>/<模型>，可选：{}）",
                    self.model,
                    if self.all_models().is_empty() {
                        "（还没有模型）".to_string()
                    } else {
                        self.all_models().join("、")
                    }
                ),
                list_row: ListRow::DefaultModel,
                field: FieldRow::Id,
            });
        }
        Ok(())
    }

    /// 当前编辑的 provider（编辑页/拉取层必然停在某个 provider 行上）
    fn current(&self) -> Option<&EndpointForm> {
        match self.list_row {
            ListRow::Provider(i) => self.endpoints.get(i),
            ListRow::DefaultModel | ListRow::Mcp(_) | ListRow::AddMcp => None,
        }
    }

    /// 当前字段的显示值（编辑态显示缓冲；导航态显示存储值）
    pub(super) fn field_value(&self) -> String {
        let Some(p) = self.current() else {
            return String::new();
        };
        if let Some(buf) = &self.editing {
            return buf.text.clone();
        }
        match self.field {
            FieldRow::Id => p.id.clone(),
            FieldRow::Name => p.name.clone(),
            FieldRow::BaseUrl => p.base_url.clone(),
            FieldRow::ApiKey => p.api_key.clone(),
            FieldRow::Protocol => p.protocol.clone(),
            FieldRow::Model(i) => p.models.get(i).map(|m| m.id.clone()).unwrap_or_default(),
            FieldRow::ModelCtx(i) => p
                .models
                .get(i)
                .map(|m| m.context_window.to_string())
                .unwrap_or_default(),
            FieldRow::ModelMaxOut(i) => p
                .models
                .get(i)
                .map(|m| m.max_output.to_string())
                .unwrap_or_default(),
            FieldRow::ModelImage(i) => p
                .models
                .get(i)
                .map(|m| if m.image { "是" } else { "否" }.to_string())
                .unwrap_or_default(),
            FieldRow::ModelLevels(i) => p
                .models
                .get(i)
                .map(|m| m.thinking_levels.clone())
                .unwrap_or_default(),
            FieldRow::ModelCost(i) => p
                .models
                .get(i)
                .map(|m| format!("{},{}", m.cost_in, m.cost_out))
                .unwrap_or_default(),
            FieldRow::ModelToolUpdates(i) => p
                .models
                .get(i)
                .map(|m| m.tool_updates.clone())
                .unwrap_or_default(),
            _ => String::new(),
        }
    }

    /// MCP 编辑页当前字段的显示值（编辑态显示缓冲；导航态显示存储值）。
    /// 形态与「＋ 添加」不是文本位，显示空
    pub fn mcp_value(&self) -> String {
        if let Some(buf) = &self.editing {
            return buf.text.clone();
        }
        let Some(server) = self.mcp_form() else {
            return String::new();
        };
        match self.mcp_field {
            McpField::Name => server.name.clone(),
            McpField::Command => server.command.clone(),
            McpField::Url => server.url.clone(),
            McpField::Row(which, i) => server.list(which).get(i).cloned().unwrap_or_default(),
            McpField::Shape | McpField::Add(_) => String::new(),
        }
    }

    /// 进编辑态的初始缓冲。密钥行（值被打码）只带「键名=」，值那格留给用户重打
    pub(super) fn mcp_edit_seed(&self) -> String {
        let value = self.mcp_value();
        if !matches!(self.mcp_field, McpField::Row(..)) {
            return value;
        }
        match masked_row_key(&value) {
            Some(key) => format!("{key}="),
            None => value,
        }
    }

    /// 光标停在的被 daemon 打码的密文行上（值以 *** 开头）。这一行的 Enter
    /// 有非默认语义——什么都不输就是保持旧值，键位行要把它说出来
    pub fn mcp_field_masked(&self) -> bool {
        let McpField::Row(which, i) = self.mcp_field else {
            return false;
        };
        let Some(server) = self.mcp_form() else {
            return false;
        };
        server
            .list(which)
            .get(i)
            .is_some_and(|line| masked_row_key(line).is_some())
    }

    /// 确认编辑（Enter）。api_key 例外：空缓冲 = 取消——没输入就是没改动，
    /// 不让「看一眼」变成「清掉 key」（真要清除用编辑态 Ctrl+K）
    pub(super) fn commit_or_cancel_edit(&mut self) {
        if self.stage == ConfigStage::Edit
            && self.field == FieldRow::ApiKey
            && self.editing.as_ref().is_some_and(|buf| buf.text.is_empty())
        {
            self.editing = None;
            return;
        }
        self.commit_edit();
    }

    /// 确认编辑：把缓冲写回字段（写入即视为有未保存改动）。两级表单各有一套
    /// 字段，按所在层分发
    pub(super) fn commit_edit(&mut self) {
        let Some(buf) = self.editing.take() else {
            return;
        };
        if self.stage == ConfigStage::McpEdit {
            self.commit_mcp_edit(buf.text);
            return;
        }
        let buf = buf.text;
        let field = self.field;
        let Some(p) = self.current_mut() else { return };
        match field {
            FieldRow::Id => p.id = buf,
            FieldRow::Name => p.name = buf,
            FieldRow::BaseUrl => p.base_url = buf,
            FieldRow::ApiKey => p.api_key = buf,
            FieldRow::Model(i) => {
                if let Some(m) = p.models.get_mut(i) {
                    m.id = buf;
                }
            }
            FieldRow::ModelCtx(i) => {
                if let Some(m) = p.models.get_mut(i) {
                    // 空串 = 0（未填，校验会点名）；非数字 = 不动（留原值）
                    let trimmed = buf.trim();
                    if trimmed.is_empty() {
                        m.context_window = 0;
                    } else if let Ok(n) = trimmed.parse::<u32>() {
                        m.context_window = n;
                    }
                }
            }
            FieldRow::ModelMaxOut(i) => {
                if let Some(m) = p.models.get_mut(i) {
                    let trimmed = buf.trim();
                    if trimmed.is_empty() {
                        m.max_output = 0;
                    } else if let Ok(n) = trimmed.parse::<u32>() {
                        m.max_output = n;
                    }
                }
            }
            FieldRow::ModelLevels(i) => {
                if let Some(m) = p.models.get_mut(i) {
                    m.thinking_levels = buf;
                }
            }
            FieldRow::ModelCost(i) => {
                // 形态「in,out」（每百万 token）；只写一个 = 输出那半留原值
                if let Some(m) = p.models.get_mut(i) {
                    let mut parts = buf.split(',');
                    if let Some(a) = parts.next() {
                        m.cost_in = a.trim().to_string();
                    }
                    if let Some(b) = parts.next() {
                        m.cost_out = b.trim().to_string();
                    }
                }
            }
            _ => {}
        }
        self.dirty = true;
    }

    /// 确认 MCP 编辑页的编辑缓冲
    fn commit_mcp_edit(&mut self, buf: String) {
        let field = self.mcp_field;
        let Some(server) = self.mcp_form_mut() else {
            return;
        };
        match field {
            McpField::Name => server.name = buf,
            McpField::Command => server.command = buf,
            McpField::Url => server.url = buf,
            McpField::Row(which, i) => {
                let Some(slot) = server.list_mut(which).get_mut(i) else {
                    return;
                };
                // 打码的密钥行只带「键名=」进来（见 masked_row_key）：值没填就是
                // 没改动，旧密钥原样保住；真要清掉整行按 d
                if masked_row_key(slot).is_some_and(|key| buf == format!("{key}=")) {
                    return;
                }
                *slot = buf;
            }
            McpField::Shape | McpField::Add(_) => {}
        }
        self.dirty = true;
    }

    /// Tab：确认后跳下一字段。provider 编辑页与 MCP 编辑页各有一套字段顺序
    pub(super) fn advance_field(&mut self) {
        if self.stage == ConfigStage::McpEdit {
            self.step_mcp_field(true);
            return;
        }
        let n = self.current().map(|p| p.models.len()).unwrap_or(0);
        self.field = self.field.next(n);
    }

    /// MCP 编辑页的字段步进（↑↓ 与 Tab 共用）。顺序读 mcp_fields，到头不环绕
    pub(super) fn step_mcp_field(&mut self, forward: bool) {
        let Some(server) = self.mcp_form() else {
            return;
        };
        let fields = mcp_fields(server);
        // 切过形态的老字段可能已不在列表里（如 stdio 的 Row(Env, i)）：落到
        // 第一个字段，用户再往下走
        let pos = fields
            .iter()
            .position(|f| *f == self.mcp_field)
            .unwrap_or(0);
        let next = if forward {
            (pos + 1).min(fields.len() - 1)
        } else {
            pos.saturating_sub(1)
        };
        self.mcp_field = fields[next];
    }

    /// a 作用的列表节：光标停在哪一节的行 / 添加行上就是那一节；停在单值字段
    /// （名字 / 形态 / 命令 / 地址）时按形态落：命令行之后是参数，地址之后是
    /// 请求头——加一行不必先把光标搬到「＋ 添加」行
    pub(super) fn mcp_active_list(&self) -> McpList {
        match self.mcp_field {
            McpField::Row(which, _) | McpField::Add(which) => which,
            McpField::Name | McpField::Shape | McpField::Command => McpList::Args,
            McpField::Url => McpList::Headers,
        }
    }

    /// 在某节末尾插入一条空行并直接进编辑态（「＋ 添加」行的 Enter 与 a 共用
    /// 这一个动作，两条入口不该各写一遍建行逻辑）
    pub(super) fn add_mcp_row(&mut self, which: McpList) {
        let Some(server) = self.mcp_form_mut() else {
            return;
        };
        let list = server.list_mut(which);
        list.push(String::new());
        let index = list.len() - 1;
        self.mcp_field = McpField::Row(which, index);
        self.editing = Some(EditBuffer::default());
        self.dirty = true;
    }

    fn current_mut(&mut self) -> Option<&mut EndpointForm> {
        match self.list_row {
            ListRow::Provider(i) => self.endpoints.get_mut(i),
            ListRow::DefaultModel | ListRow::Mcp(_) | ListRow::AddMcp => None,
        }
    }

    /// MCP 编辑页正在改的 server（编辑页必然停在某个 MCP 行上）
    fn mcp_form(&self) -> Option<&McpServerForm> {
        match self.list_row {
            ListRow::Mcp(i) => self.mcp_servers.get(i),
            ListRow::DefaultModel | ListRow::Provider(_) | ListRow::AddMcp => None,
        }
    }

    fn mcp_form_mut(&mut self) -> Option<&mut McpServerForm> {
        match self.list_row {
            ListRow::Mcp(i) => self.mcp_servers.get_mut(i),
            ListRow::DefaultModel | ListRow::Provider(_) | ListRow::AddMcp => None,
        }
    }
}

impl Default for ConfigFormState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use crate::app::input::EditBuffer;
    use crate::app::overlay::config_form::{ConfigStage, from_json};
    use crate::tests::agent_config_json;

    use super::*;

    #[test]
    fn list_row_navigation_covers_all_sections() {
        // 一路 ↓：默认模型 → endpoints → MCP server → 「＋ 新增 MCP server」
        assert_eq!(ListRow::DefaultModel.next(2, 2), ListRow::Provider(0));
        assert_eq!(ListRow::Provider(0).next(2, 2), ListRow::Provider(1));
        assert_eq!(ListRow::Provider(1).next(2, 2), ListRow::Mcp(0));
        assert_eq!(ListRow::Mcp(0).next(2, 2), ListRow::Mcp(1));
        assert_eq!(ListRow::Mcp(1).next(2, 2), ListRow::AddMcp);
        assert_eq!(ListRow::AddMcp.next(2, 2), ListRow::AddMcp);
        // ↑ 原路返回
        assert_eq!(ListRow::AddMcp.prev(2, 2), ListRow::Mcp(1));
        assert_eq!(ListRow::Mcp(0).prev(2, 2), ListRow::Provider(1));
        assert_eq!(ListRow::Provider(0).prev(2, 2), ListRow::DefaultModel);
        assert_eq!(ListRow::DefaultModel.prev(2, 2), ListRow::DefaultModel);
        // 空节不占位：没有 MCP server 时 provider 之后直接是新增行
        assert_eq!(ListRow::Provider(1).next(2, 0), ListRow::AddMcp);
        assert_eq!(ListRow::AddMcp.prev(2, 0), ListRow::Provider(1));
        // MCP 是按「有没有」计入的，没有 provider 也能站在它上面
        assert_eq!(ListRow::DefaultModel.next(0, 1), ListRow::Mcp(0));
        assert_eq!(ListRow::Mcp(0).prev(0, 1), ListRow::DefaultModel);
        assert_eq!(ListRow::DefaultModel.next(0, 0), ListRow::AddMcp);
    }

    #[test]
    fn all_models_flattens_across_providers() {
        let form = from_json(&agent_config_json());
        // 选择串 <端点>/<模型>：裸模型名装配时认不出来
        assert_eq!(
            form.all_models(),
            vec!["deepseek/m1".to_string(), "deepseek/mv".to_string()]
        );
    }

    #[test]
    fn validate_reports_which_provider_is_incomplete() {
        let mut form = from_json(&agent_config_json());
        assert!(form.validate().is_ok());
        form.endpoints[0].base_url = "  ".into();
        let err = form.validate().expect_err("接口地址空必须拦下");
        assert!(err.message.contains("DeepSeek"), "错误里指名道姓: {err:?}");
        assert!(err.message.contains("接口地址"));
        assert_eq!(err.field, FieldRow::BaseUrl, "报错要指到那一行");
    }

    /// 缺能力声明就地拦下并指到那一行（保存不再打到 daemon 才报「缺能力声明」）
    #[test]
    fn validate_names_the_missing_capability_and_points_at_its_row() {
        let mut form = from_json(&agent_config_json());
        form.endpoints[0].models[1].context_window = 0;
        let err = form.validate().expect_err("context_window 为 0 必须拦下");
        assert!(err.message.contains("context_window"), "{err:?}");
        assert!(err.message.contains("mv"), "要点名哪个模型: {err:?}");
        assert_eq!(err.list_row, ListRow::Provider(0));
        assert_eq!(err.field, FieldRow::ModelCtx(1), "光标落在那一行");

        form = from_json(&agent_config_json());
        form.endpoints[0].models[0].max_output = 0;
        let err = form.validate().expect_err("max_output 为 0 必须拦下");
        assert_eq!(err.field, FieldRow::ModelMaxOut(0));
    }

    /// 默认模型必须是选择串 <端点>/<模型>：裸模型名会被装配拒掉
    #[test]
    fn validate_rejects_a_bare_default_model_name() {
        let mut form = from_json(&agent_config_json());
        form.model = "mv".into();
        let err = form.validate().expect_err("裸模型名不是选择串");
        assert_eq!(err.list_row, ListRow::DefaultModel);
        assert!(err.message.contains("deepseek/mv"), "{err:?}");
    }

    /// addition_only 只由 responses 支持：表单本地就拦下并指到工具更新行
    #[test]
    fn validate_rejects_addition_only_on_non_responses_protocol() {
        let mut agent = agent_config_json();
        agent["endpoints"][0]["protocol"] = serde_json::json!("chat");
        agent["endpoints"][0]["models"][0]["capabilities"]["tool_updates"] =
            serde_json::json!("addition_only");
        let form = from_json(&agent);
        let err = form
            .validate()
            .expect_err("chat 协议声明 addition_only 必须拒");
        assert!(err.message.contains("addition_only"), "{err:?}");
        assert!(err.message.contains("responses"), "{err:?}");
        assert_eq!(err.field, FieldRow::ModelToolUpdates(0));
    }

    #[test]
    fn api_key_empty_buffer_enter_cancels_instead_of_clearing() {
        let mut form = from_json(&agent_config_json());
        form.stage = ConfigStage::Edit;
        form.list_row = ListRow::Provider(0);
        // 空缓冲 Enter = 取消：key 保持打码值，不算有改动
        form.field = FieldRow::ApiKey;
        form.editing = Some(EditBuffer::default());
        form.commit_or_cancel_edit();
        assert_eq!(form.endpoints[0].api_key, "***3456");
        assert!(!form.dirty);
        // 有输入 = 正常提交（dirty 置位）
        form.editing = Some("sk-new".to_string().into());
        form.commit_or_cancel_edit();
        assert_eq!(form.endpoints[0].api_key, "sk-new");
        assert!(form.dirty);
    }
}
