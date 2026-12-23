//! /config 表单的按键语义（impl App；纯状态操作，渲染与 IO 在别处）。

use crate::app::App;
use crate::app::input::EditBuffer;
use crate::app::overlay::list_nav_key;

use super::endpoint_form::{EndpointForm, FieldRow, ModelForm, protocols};
use super::form_state::{ConfigStage, ListRow};
use super::mcp_form::{McpField, McpServerForm, McpShape};

impl App {
    pub(crate) fn handle_config_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::{KeyCode, KeyModifiers};

        // 编辑态优先：Esc 取消、Enter 确认、Ctrl+S 保存（都不动缓冲），其余都是
        // 文本编辑动作，落在缓冲的光标上
        if self.config_form.editing.is_some() {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            match key.code {
                KeyCode::Esc => self.config_form.editing = None,
                // 确认（api_key 空缓冲 = 取消，见 commit_or_cancel_edit）
                KeyCode::Enter => self.config_form.commit_or_cancel_edit(),
                // Tab：确认并跳下一字段（表单流转惯例，整张表单一路 Tab 填完）
                KeyCode::Tab => {
                    self.config_form.commit_or_cancel_edit();
                    self.config_form.advance_field();
                }
                // Ctrl+K：api_key 专用「清除」（置空确认）——空缓冲 Enter 是
                // 取消，真想清掉 key 走这里
                KeyCode::Char('k') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    if self.config_form.stage == ConfigStage::Edit
                        && self.config_form.field == FieldRow::ApiKey
                    {
                        self.config_form.editing = Some(EditBuffer::default());
                        self.config_form.commit_edit();
                    }
                }
                // Ctrl+S：先把眼前这格确认，再存——存的是屏幕上看到的内容。
                // 裸 s 在编辑态是普通字符（用户正在打字），所以这条只在带
                // 修饰键时成立
                KeyCode::Char('s') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.config_form.commit_or_cancel_edit();
                    self.request_config_save();
                }
                _ => {
                    let Some(buf) = self.config_form.editing.as_mut() else {
                        return;
                    };
                    let alt = key.modifiers.contains(KeyModifiers::ALT);
                    match key.code {
                        KeyCode::Backspace => buf.backspace(),
                        KeyCode::Delete => buf.delete(),
                        KeyCode::Left => buf.move_left(),
                        KeyCode::Right => buf.move_right(),
                        KeyCode::Home => buf.move_home(),
                        KeyCode::End => buf.move_end(),
                        // Ctrl+A / Ctrl+E：行首 / 行尾（与主输入框同一套习惯）
                        KeyCode::Char('a') if ctrl => buf.move_home(),
                        KeyCode::Char('e') if ctrl => buf.move_end(),
                        KeyCode::Char('u') if ctrl => {
                            buf.clear();
                        }
                        // 带 Ctrl / Alt 的字符不是文本：终端把未绑定的组合键送成
                        // 「字符 + 修饰键」，插进字段就是一个莫名的字母
                        KeyCode::Char(c) if !c.is_control() && !ctrl && !alt => buf.insert_char(c),
                        _ => {}
                    }
                }
            }
            return;
        }

        match self.config_form.stage {
            ConfigStage::List => self.handle_config_list_key(key),
            ConfigStage::Edit => self.handle_config_edit_key(key),
            ConfigStage::McpEdit => self.handle_config_mcp_key(key),
            ConfigStage::PickModel | ConfigStage::PickMcpShape | ConfigStage::PickDefault => {
                self.handle_config_pick_key(key)
            }
        }
    }

    /// 列表页：↑↓ 导航（默认模型行 → endpoints → MCP server 一路走）、Enter
    /// 按行分发、a 新增（按所在节）、d 删整段（两段式确认）、s / Ctrl+S 保存
    fn handle_config_list_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::KeyCode;
        // 除 Esc 外的任何操作都重置退出确认（解锁后又改了东西，重新确认）
        let armed = self.config_form.exit_armed;
        self.config_form.exit_armed = false;
        // 删除确认同理：任何按键（尤其是移动光标）都让上一次 d 作废，下面的
        // d 分支自己重新武装
        let delete_armed = self.config_form.delete_confirm_live();
        self.config_form.delete_armed_at = None;
        let n = self.config_form.endpoints.len();
        let m = self.config_form.mcp_servers.len();
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                self.config_form.list_row = self.config_form.list_row.prev(n, m);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.config_form.list_row = self.config_form.list_row.next(n, m);
            }
            KeyCode::Enter => match self.config_form.list_row {
                // 默认模型行 → 选模型层（选模型是一等动作，不藏在循环切换里）
                ListRow::DefaultModel => {
                    let models = self.config_form.all_models();
                    if models.is_empty() {
                        self.config_form.message =
                            Some("还没有可选的模型（先在 provider 里添加）".into());
                    } else {
                        self.config_form.pick_selected = models
                            .iter()
                            .position(|m| *m == self.config_form.model)
                            .unwrap_or(0);
                        self.config_form.pick_items = models;
                        self.config_form.pick_filter.clear();
                        self.config_form.stage = ConfigStage::PickDefault;
                    }
                }
                ListRow::Provider(i) => {
                    if self.config_form.endpoints.get(i).is_some() {
                        self.config_form.stage = ConfigStage::Edit;
                        self.config_form.field = FieldRow::Id;
                        self.config_form.message = None;
                    }
                }
                // MCP server 行 → 它自己的字段编辑页
                ListRow::Mcp(i) => {
                    if self.config_form.mcp_servers.get(i).is_some() {
                        self.config_form.stage = ConfigStage::McpEdit;
                        self.config_form.mcp_field = McpField::Name;
                        self.config_form.message = None;
                    }
                }
                // 「＋ 新增 MCP server」行：先选形态，再填字段
                ListRow::AddMcp => self.begin_new_mcp_server(),
            },
            // a 新增（按光标所在节）：provider 节加 provider（id 待填，唯一可
            // 编辑 id 的时机），MCP 节加 server（先选形态）
            KeyCode::Char('a') => match self.config_form.list_row {
                ListRow::Mcp(_) | ListRow::AddMcp => self.begin_new_mcp_server(),
                ListRow::DefaultModel | ListRow::Provider(_) => {
                    self.config_form.endpoints.push(EndpointForm {
                        id: String::new(),
                        name: String::new(),
                        protocol: "chat".into(),
                        base_url: String::new(),
                        api_key: String::new(),
                        env_key: String::new(),
                        models: vec![],
                        id_locked: false,
                        // 新建的 provider 没有原始 JSON：从空对象起步
                        raw: serde_json::Value::Object(serde_json::Map::new()),
                    });
                    self.config_form.list_row =
                        ListRow::Provider(self.config_form.endpoints.len() - 1);
                    self.config_form.stage = ConfigStage::Edit;
                    self.config_form.field = FieldRow::Id;
                    self.config_form.editing = Some(EditBuffer::default());
                    self.config_form.dirty = true;
                }
            },
            // d：删整段（provider / MCP server）。整段删除不可撤销——带 key、
            // 带模型、带命令行，误触一下全没了，所以按两下才真删：第一下把这
            // 一行变成「再按 d 确认删除」，移动光标或超过窗口就作废
            KeyCode::Char('d') => {
                if matches!(
                    self.config_form.list_row,
                    ListRow::Provider(_) | ListRow::Mcp(_)
                ) {
                    if delete_armed {
                        self.delete_list_row();
                    } else {
                        self.config_form.delete_armed_at = Some(std::time::Instant::now());
                    }
                }
            }
            // r 重新拉 MCP 失败原因：连上还是连不上是 daemon 那边的事，本地猜不
            // 出来。编辑到一半也按得动——不必关掉表单（那会丢掉没保存的改动）
            KeyCode::Char('r') => {
                self.request_mcp_status();
                self.config_form.message = Some("正在刷新 MCP 状态…".into());
            }
            KeyCode::Char('s') => {
                self.request_config_save();
            }
            // 有未保存改动时二次确认（第二次 Esc 才真退出）
            KeyCode::Esc => {
                if self.config_form.dirty {
                    if armed {
                        self.picker.close();
                    } else {
                        self.config_form.exit_armed = true;
                        self.config_form.message =
                            Some("有未保存改动：再按 Esc 放弃，s 保存".into());
                    }
                } else {
                    self.picker.close();
                }
            }
            _ => {}
        }
    }

    /// 列表页删掉光标所在的整段（provider / MCP server）。调用方已过两段式
    /// 确认，这里只管删和光标落点
    fn delete_list_row(&mut self) {
        match self.config_form.list_row {
            ListRow::Provider(i) => {
                // provider 至少要留一个（保存校验也要求非空）
                if self.config_form.endpoints.len() <= 1 {
                    self.config_form.message = Some("至少保留一个 provider".into());
                    return;
                }
                self.config_form.endpoints.remove(i);
                let n = self.config_form.endpoints.len();
                self.config_form.list_row = ListRow::Provider(i.min(n - 1));
            }
            // MCP 节删空是合法的：没有 MCP server 就是没有这一能力
            ListRow::Mcp(i) => {
                self.config_form.mcp_servers.remove(i);
                let m = self.config_form.mcp_servers.len();
                self.config_form.list_row = if m == 0 {
                    ListRow::AddMcp
                } else {
                    ListRow::Mcp(i.min(m - 1))
                };
            }
            ListRow::DefaultModel | ListRow::AddMcp => return,
        }
        self.config_form.dirty = true;
        self.config_form.message = Some("已删除（s 保存生效，退出则放弃）".into());
    }

    /// 新增 MCP server 的第一步：选形态。形态决定后面填哪些字段（stdio 是
    /// 命令 / 参数 / 环境变量，HTTP 是地址 / 请求头），所以先问再建
    fn begin_new_mcp_server(&mut self) {
        self.config_form.pick_items = McpShape::ALL
            .iter()
            .map(|shape| shape.label().to_string())
            .collect();
        self.config_form.pick_selected = 0;
        self.config_form.pick_filter.clear();
        self.config_form.stage = ConfigStage::PickMcpShape;
        self.config_form.message = None;
    }

    /// 编辑页：↑↓ 字段导航、Enter 编辑/新增模型、←→ 切协议、空格切视觉、
    /// d 删模型、r 拉取模型列表、s 保存
    fn handle_config_edit_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::KeyCode;
        // 编辑页必然停在某个 provider 行上
        let pi = match self.config_form.list_row {
            ListRow::Provider(i) => i,
            ListRow::DefaultModel | ListRow::Mcp(_) | ListRow::AddMcp => return,
        };
        let models_len = self
            .config_form
            .endpoints
            .get(pi)
            .map(|p| p.models.len())
            .unwrap_or(0);
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => {
                // prev 与 next 同签名：AddModel 的上一行依赖模型数在内部处理
                self.config_form.field = self.config_form.field.prev(models_len);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.config_form.field = self.config_form.field.next(models_len);
            }
            KeyCode::Left | KeyCode::Right
                // 协议循环切换（只在协议字段上生效）
                if self.config_form.field == FieldRow::Protocol =>
            {
                let step = if key.code == KeyCode::Left { protocols().len() - 1 } else { 1 };
                if let Some(p) = self.config_form.endpoints.get_mut(pi) {
                    let idx = protocols()
                        .iter()
                        .position(|w| *w == p.protocol)
                        .map(|i| (i + step) % protocols().len())
                        .unwrap_or(0);
                    p.protocol = protocols()[idx].to_string();
                    self.config_form.dirty = true;
                    // 切换即反馈（协议选错是 404 的头号来源，让用户看见切成了什么）
                    self.config_form.message = Some(format!("协议 → {}", p.protocol));
                }
            }
            KeyCode::Left | KeyCode::Right
                if matches!(self.config_form.field, FieldRow::ModelToolUpdates(_)) =>
            {
                if let FieldRow::ModelToolUpdates(i) = self.config_form.field
                    && let Some(p) = self.config_form.endpoints.get_mut(pi)
                    && let Some(m) = p.models.get_mut(i)
                {
                    use wem_protocol::settings::ToolUpdateConfig;
                    let current =
                        ToolUpdateConfig::from_str_name(&m.tool_updates).unwrap_or_default();
                    let step = if key.code == KeyCode::Left {
                        ToolUpdateConfig::ALL.len() - 1
                    } else {
                        1
                    };
                    let idx = ToolUpdateConfig::ALL
                        .iter()
                        .position(|value| *value == current)
                        .map(|idx| (idx + step) % ToolUpdateConfig::ALL.len())
                        .unwrap_or(0);
                    m.tool_updates = ToolUpdateConfig::ALL[idx].as_str().to_string();
                    self.config_form.dirty = true;
                    self.config_form.message =
                        Some(format!("工具更新 → {}", m.tool_updates));
                }
            }
            KeyCode::Enter => match self.config_form.field {
                // id 锁定的字段不给编辑（旧 key 还原按 id 匹配）
                FieldRow::Id if self
                    .config_form
                    .endpoints
                    .get(pi)
                    .is_some_and(|p| p.id_locked) => {}
                FieldRow::Protocol | FieldRow::ModelToolUpdates(_) | FieldRow::AddModel => {
                    // 协议不用文本编辑（←→ 切）；添加模型：新增空行并直接进编辑
                    if self.config_form.field == FieldRow::AddModel
                        && let Some(p) = self.config_form.endpoints.get_mut(pi)
                    {
                        p.models.push(ModelForm::blank(""));
                        self.config_form.field = FieldRow::Model(p.models.len() - 1);
                        self.config_form.editing = Some(EditBuffer::default());
                        self.config_form.dirty = true;
                    }
                }
                _ => {
                    // api_key 从空开始输：打码值不可编辑（*** 开头保存时会被
                    // daemon 还原成旧值，追加在打码值上的新输入会整个丢掉）
                    let initial = if self.config_form.field == FieldRow::ApiKey {
                        String::new()
                    } else {
                        self.config_form.field_value()
                    };
                    if self.config_form.field == FieldRow::ApiKey {
                        self.config_form.message =
                            Some("留空 Enter=不改 · Ctrl+K=清除".into());
                    }
                    self.config_form.editing = Some(initial.into());
                }
            },
            // 空格：模型行切换视觉开关
            KeyCode::Char(' ') => {
                if let Some(i) = self.config_form.field.model_index()
                    && let Some(p) = self.config_form.endpoints.get_mut(pi)
                    && let Some(m) = p.models.get_mut(i)
                {
                    match self.config_form.field {
                        FieldRow::ModelImage(_) => {
                            m.image = !m.image;
                            self.config_form.dirty = true;
                        }
                        // 文本行上空格是普通字符（进编辑态由 Enter 负责）
                        _ => {}
                    }
                }
            }
            // d：删除模型行（id 行或上下文行都算「当前模型」，一并删除）
            KeyCode::Char('d')
                if let Some(i) = self.config_form.field.model_index() =>
            {
                if let Some(p) = self.config_form.endpoints.get_mut(pi) {
                    p.models.remove(i);
                    let n = p.models.len();
                    self.config_form.field = if n == 0 {
                        FieldRow::ApiKey
                    } else {
                        FieldRow::Model(i.min(n - 1))
                    };
                    self.config_form.dirty = true;
                }
            }
            // r：从服务商拉取模型列表（参数齐不齐、提示什么都在 request_provider_models；
            // 结果进 PickModel 层）
            KeyCode::Char('r') => self.request_provider_models(),
            // s：保存（与列表页同一动作；编辑态下 s 是普通字符，走不到这里）
            KeyCode::Char('s') => {
                self.request_config_save();
            }
            KeyCode::Esc => {
                self.config_form.stage = ConfigStage::List;
            }
            _ => {}
        }
    }

    /// MCP server 编辑页：↑↓ 字段导航、Enter 编辑 / 新增一行、←→ 切形态、
    /// a 在当前列表尾部加一行、d 删当前行、s / Ctrl+S 保存。字段顺序读
    /// mcp_fields（按形态展开）
    fn handle_config_mcp_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::KeyCode;
        // 编辑页必然停在某个 server 行上；对不上就退回列表（不留死态）
        let mi = match self.config_form.list_row {
            ListRow::Mcp(i) if self.config_form.mcp_servers.get(i).is_some() => i,
            _ => {
                self.config_form.stage = ConfigStage::List;
                return;
            }
        };
        let shape = self.config_form.mcp_servers[mi].shape;
        let field = self.config_form.mcp_field;
        match key.code {
            KeyCode::Up | KeyCode::Char('k') => self.config_form.step_mcp_field(false),
            KeyCode::Down | KeyCode::Char('j') => self.config_form.step_mcp_field(true),
            // ←→：形态切换。切完光标停在形态行——它是两种形态都有的一行，
            // 原来的列表行（如 env 第 0 行）可能已经不存在
            KeyCode::Left | KeyCode::Right if field == McpField::Shape => {
                self.config_form.mcp_servers[mi].shape = shape.toggled();
                self.config_form.dirty = true;
                self.config_form.message = Some(format!("形态 → {}", shape.toggled().label()));
            }
            KeyCode::Enter => match field {
                McpField::Name | McpField::Command | McpField::Url | McpField::Row(..) => {
                    self.config_form.editing = Some(self.config_form.mcp_edit_seed().into());
                }
                // ＋ 添加：新增一行并直接进编辑（参数 / 环境变量 / 请求头同一个动作）
                McpField::Add(which) => self.config_form.add_mcp_row(which),
                // 形态不用文本编辑（←→ 切）
                McpField::Shape => {}
            },
            // a：在当前列表尾部直接加一行并进编辑态，等价于把光标搬到「＋
            // 添加」行再回车——加一条参数本来就不该先走几行
            KeyCode::Char('a') => {
                let which = self.config_form.mcp_active_list();
                self.config_form.add_mcp_row(which);
            }
            // d：删当前列表行（名字 / 形态 / 命令 / 地址不是列表行，不删）。
            // 删完光标落到同节的「＋ 添加」行（删到空时它是这一节唯一的落点）
            KeyCode::Char('d') => {
                // 只对真的存在的那一行生效：切过形态留下的旧光标可能指向已经
                // 不存在的行，按 d 什么都不该发生（更不能因此标成有改动）
                if let McpField::Row(which, i) = field
                    && i < self.config_form.mcp_servers[mi].list(which).len()
                {
                    let list = self.config_form.mcp_servers[mi].list_mut(which);
                    list.remove(i);
                    self.config_form.mcp_field = McpField::Add(which);
                    self.config_form.dirty = true;
                }
            }
            // s / Ctrl+S 同一动作（终端里 Ctrl+S 常被流控吃掉，s 是主路径）
            KeyCode::Char('s') => {
                self.request_config_save();
            }
            KeyCode::Esc => {
                self.config_form.stage = ConfigStage::List;
            }
            _ => {}
        }
    }

    /// 选择层（PickModel / PickMcpShape / PickDefault）：↑↓ 导航、Enter 执行、
    /// Esc 返回。导航 / 过滤 / 退格走公共实现（overlay::list_nav_key）
    fn handle_config_pick_key(&mut self, key: crossterm::event::KeyEvent) {
        use crossterm::event::KeyCode;
        let len = self.config_form.filtered_pick_items().len();
        if list_nav_key(
            key,
            &mut self.config_form.pick_selected,
            len,
            Some(&mut self.config_form.pick_filter),
            &[],
        ) {
            return;
        }
        match key.code {
            KeyCode::Enter => match self.config_form.stage {
                // 添加选中模型进当前 provider（去重；可连续加，已添加的标 ✓）
                ConfigStage::PickModel => {
                    let picked = self
                        .config_form
                        .filtered_pick_items()
                        .get(self.config_form.pick_selected)
                        .map(|s| s.to_string());
                    if let ListRow::Provider(pi) = self.config_form.list_row
                        && let Some(id) = picked
                        && let Some(p) = self.config_form.endpoints.get_mut(pi)
                        && !p.models.iter().any(|m| m.id == id)
                    {
                        p.models.push(ModelForm::blank(&id));
                        // 光标挪到刚加的行：回编辑页直接就能改视觉开关
                        self.config_form.field = FieldRow::Model(p.models.len() - 1);
                        self.config_form.dirty = true;
                    }
                }
                // 选定默认模型回列表
                ConfigStage::PickDefault => {
                    let picked = self
                        .config_form
                        .filtered_pick_items()
                        .get(self.config_form.pick_selected)
                        .map(|s| s.to_string());
                    if let Some(m) = picked {
                        self.config_form.model = m;
                        self.config_form.stage = ConfigStage::List;
                        self.config_form.dirty = true;
                    }
                }
                // 选定形态：建一个空白 server 并直接进编辑页填名字
                ConfigStage::PickMcpShape => {
                    let picked = self
                        .config_form
                        .filtered_pick_items()
                        .get(self.config_form.pick_selected)
                        .and_then(|label| McpShape::from_label(label));
                    if let Some(shape) = picked {
                        self.config_form.mcp_servers.push(McpServerForm::new(shape));
                        let i = self.config_form.mcp_servers.len() - 1;
                        self.config_form.list_row = ListRow::Mcp(i);
                        self.config_form.mcp_field = McpField::Name;
                        self.config_form.stage = ConfigStage::McpEdit;
                        self.config_form.editing = Some(EditBuffer::default());
                        self.config_form.dirty = true;
                    }
                }
                _ => {}
            },
            KeyCode::Esc => {
                self.config_form.stage = match self.config_form.stage {
                    ConfigStage::PickModel => ConfigStage::Edit,
                    _ => ConfigStage::List,
                };
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyCode;

    use super::*;
    use crate::app::OverlayKind;
    use crate::app::overlay::config_form::mcp_form::McpList;
    use crate::app::overlay::config_form::{from_json, to_json};
    use crate::tests::{agent_config_json, ctrl, key, test_app};

    /// 逐字符打进当前编辑缓冲（编辑态下普通字符直接进缓冲）
    fn type_text(app: &mut App, text: &str) {
        for ch in text.chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
    }

    /// 一台 stdio server（只有名字与命令，够过保存校验）
    fn stdio_server(name: &str) -> McpServerForm {
        McpServerForm {
            name: name.into(),
            command: "npx".into(),
            ..McpServerForm::new(McpShape::Stdio)
        }
    }

    /// 已经停在 /config 表单上的 App（provider 用样例配置的那套）
    async fn mcp_app() -> App {
        let mut app = test_app().await;
        app.picker.open(OverlayKind::Config);
        app.config_form = from_json(&agent_config_json());
        app
    }

    /// 键位走一遍新增 stdio server：列表 → 选形态 → 编辑页填名字 / 命令 /
    /// 参数 / 环境变量，序列化出的形状只带 stdio 该有的字段
    #[tokio::test]
    async fn mcp_stdio_server_built_by_keys_serializes_command_args_env() {
        let mut app = mcp_app().await;
        app.config_form.list_row = ListRow::AddMcp;

        // 「＋ 新增 MCP server」行 Enter = 先选形态；默认选中第一项 stdio
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.config_form.stage, ConfigStage::PickMcpShape);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.config_form.stage, ConfigStage::McpEdit);
        assert_eq!(app.config_form.mcp_servers.len(), 1);

        // 名字：新建即进编辑态，打完 Enter 确认
        type_text(&mut app, "github");
        app.handle_key(key(KeyCode::Enter));
        // 名字 → 形态 → 命令
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.config_form.mcp_field, McpField::Command);
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "npx");
        app.handle_key(key(KeyCode::Enter));

        // 命令之后是「＋ 添加参数」：Enter 建一行并直接进编辑
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.config_form.mcp_field, McpField::Add(McpList::Args));
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "-y");
        app.handle_key(key(KeyCode::Enter));
        // 第二行参数：再走一次「＋ 添加参数」
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "@modelcontextprotocol/server-github");
        app.handle_key(key(KeyCode::Enter));

        // 参数之后是环境变量：下移两行（经过「＋ 添加参数」）
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.config_form.mcp_field, McpField::Add(McpList::Env));
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "GITHUB_TOKEN=${GH_TOKEN}");
        app.handle_key(key(KeyCode::Enter));

        let payload = to_json(&app.config_form).expect("KEY=VALUE 行都合法");
        assert_eq!(
            payload["mcp_servers"],
            serde_json::json!([{
                "name": "github",
                "command": "npx",
                "args": ["-y", "@modelcontextprotocol/server-github"],
                "env": { "GITHUB_TOKEN": "${GH_TOKEN}" },
            }])
        );
    }

    /// HTTP 形态：没有命令 / 参数 / 环境变量，只有地址与请求头
    #[tokio::test]
    async fn mcp_http_server_built_by_keys_serializes_url_and_headers() {
        let mut app = mcp_app().await;
        app.config_form.list_row = ListRow::AddMcp;

        // 选形态层的第二项是 http
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.config_form.stage, ConfigStage::McpEdit);

        type_text(&mut app, "hosted");
        app.handle_key(key(KeyCode::Enter));
        // 名字 → 形态 → 地址
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.config_form.mcp_field, McpField::Url);
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "https://mcp.example.com/mcp");
        app.handle_key(key(KeyCode::Enter));

        // 地址之后是「＋ 添加请求头」
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.config_form.mcp_field, McpField::Add(McpList::Headers));
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "Authorization=Bearer ${MCP_TOKEN}");
        app.handle_key(key(KeyCode::Enter));

        let payload = to_json(&app.config_form).expect("KEY=VALUE 行都合法");
        assert_eq!(
            payload["mcp_servers"],
            serde_json::json!([{
                "name": "hosted",
                "url": "https://mcp.example.com/mcp",
                "headers": { "Authorization": "Bearer ${MCP_TOKEN}" },
            }])
        );
    }

    /// 删 server（d）与删列表行（d）都要落到能继续操作的位置，序列化里不再有它
    #[tokio::test]
    async fn mcp_delete_removes_server_and_list_row() {
        let mut app = mcp_app().await;
        app.config_form.mcp_servers = vec![
            McpServerForm {
                name: "keep".into(),
                command: "npx".into(),
                args: vec!["-y".into()],
                ..McpServerForm::new(McpShape::Stdio)
            },
            McpServerForm {
                name: "drop".into(),
                command: "uvx".into(),
                ..McpServerForm::new(McpShape::Stdio)
            },
        ];
        app.config_form.list_row = ListRow::Mcp(1);
        // 列表页的整段删除是两段式：第一下只武装，第二下才真删
        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.config_form.mcp_servers.len(), 1, "d 删掉选中的 server");
        assert_eq!(app.config_form.list_row, ListRow::Mcp(0), "光标落回剩下的");

        // 编辑页里删掉唯一的参数行：光标落到「＋ 添加参数」，列表里不再有它
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.config_form.mcp_field, McpField::Row(McpList::Args, 0));
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.config_form.mcp_field, McpField::Add(McpList::Args));
        let payload = to_json(&app.config_form).expect("剩下的内容都能表达");
        assert_eq!(
            payload["mcp_servers"],
            serde_json::json!([{ "name": "keep", "command": "npx" }]),
            "删掉参数行后 args 不再落盘"
        );
    }

    /// ←→ 切形态：两种形态的字段各存一份，只有落盘时按当前形态挑字段
    #[tokio::test]
    async fn mcp_shape_switches_with_arrows() {
        let mut app = mcp_app().await;
        app.config_form.mcp_servers = vec![McpServerForm {
            name: "srv".into(),
            command: "npx".into(),
            env: vec!["TOKEN=${T}".into()],
            ..McpServerForm::new(McpShape::Stdio)
        }];
        app.config_form.list_row = ListRow::Mcp(0);
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Down));
        assert_eq!(app.config_form.mcp_field, McpField::Shape);

        app.handle_key(key(KeyCode::Right));
        assert_eq!(app.config_form.mcp_servers[0].shape, McpShape::Http);
        app.handle_key(key(KeyCode::Left));
        assert_eq!(app.config_form.mcp_servers[0].shape, McpShape::Stdio);
        assert_eq!(
            app.config_form.mcp_servers[0].command, "npx",
            "切形态不该丢掉另一形态的字段"
        );
    }

    /// 打码的密钥行：显示打码值，回车进编辑只带「键名=」——什么都不输入就
    /// 确认等于没改动（旧密钥原样回传），真敲了新值才替换
    #[tokio::test]
    async fn masked_secret_row_keeps_the_key_until_a_new_value_is_typed() {
        let mut app = mcp_app().await;
        app.config_form.mcp_servers = vec![McpServerForm {
            name: "hosted".into(),
            url: "https://mcp.example.com/mcp".into(),
            headers: vec!["Authorization=***-key".into()],
            ..McpServerForm::new(McpShape::Http)
        }];
        app.config_form.stage = ConfigStage::McpEdit;
        app.config_form.list_row = ListRow::Mcp(0);
        app.config_form.mcp_field = McpField::Row(McpList::Headers, 0);
        app.config_form.dirty = false;

        // 导航态显示的就是打码值；进编辑态缓冲只带键名
        assert_eq!(app.config_form.mcp_value(), "Authorization=***-key");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.config_form.mcp_value(), "Authorization=");

        // 什么都不输入就确认：密钥行原样不动，也不算有改动
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            to_json(&app.config_form).expect("打码值能表达")["mcp_servers"],
            serde_json::json!([{
                "name": "hosted",
                "url": "https://mcp.example.com/mcp",
                "headers": { "Authorization": "***-key" },
            }])
        );
        assert!(!app.config_form.dirty, "没改动就不该置位未保存");

        // 真输入新值才替换
        app.handle_key(key(KeyCode::Enter));
        type_text(&mut app, "Bearer sk-new");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            to_json(&app.config_form).expect("新值能表达")["mcp_servers"][0]["headers"],
            serde_json::json!({ "Authorization": "Bearer sk-new" })
        );
        assert!(app.config_form.dirty);
    }

    /// 列表页 r：重新拉一次失败原因（编辑到一半也能按，不必关表单丢改动）
    #[tokio::test]
    async fn list_refresh_key_refetches_mcp_failures() {
        use crate::app::async_ops::BackendCommand;

        let mut app = mcp_app().await;
        app.drain_backend_commands();
        app.handle_key(key(KeyCode::Char('r')));

        let commands = app.drain_backend_commands();
        assert!(
            matches!(commands[0].command, BackendCommand::ReadMcpFailures),
            "r 要重新拉 agent.mcp.status"
        );
    }

    /// 列表页删整段要按两下：第一下只把这一行变成「再按 d 确认删除」，移动
    /// 光标或超过窗口就作废——整段（带 key、带模型、带命令行）删错了没有
    /// 撤销途径，一次误触不该丢掉它
    #[tokio::test]
    async fn list_delete_needs_a_second_press_within_the_window() {
        let mut app = mcp_app().await;
        app.config_form.mcp_servers = vec![stdio_server("a"), stdio_server("b")];
        app.config_form.list_row = ListRow::Mcp(1);

        // 第一击：只武装，server 还在
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.config_form.mcp_servers.len(), 2, "第一击不删");
        assert!(app.config_form.delete_confirm_live(), "进入删除确认");

        // 第二击：真删，删完不再武装
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.config_form.mcp_servers.len(), 1);
        assert_eq!(app.config_form.mcp_servers[0].name, "a");
        assert!(!app.config_form.delete_confirm_live());

        // 移动光标让上一次 d 作废：再按 d 只是重新武装
        app.config_form.mcp_servers.push(stdio_server("c"));
        app.config_form.list_row = ListRow::Mcp(0);
        app.handle_key(key(KeyCode::Char('d')));
        app.handle_key(key(KeyCode::Down));
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.config_form.mcp_servers.len(), 2, "移动光标后要重新确认");

        // 窗口过期同理（用过期时刻代替真等 3 秒）
        app.config_form.delete_armed_at = Some(
            std::time::Instant::now()
                - super::super::form_state::DELETE_ARM_WINDOW
                - std::time::Duration::from_millis(1),
        );
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.config_form.mcp_servers.len(), 2, "窗口过了要重新确认");

        // 上一次 d 刚把确认重新装上；随便一个键（这里是一次光标移动）让它作废
        app.handle_key(key(KeyCode::Up));

        // provider 也是整段（带 key 与模型）：同一套两段式
        let extra = app.config_form.endpoints[0].clone();
        app.config_form.endpoints.push(extra);
        app.config_form.list_row = ListRow::Provider(1);
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.config_form.endpoints.len(), 2, "第一击不删 provider");
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(app.config_form.endpoints.len(), 1);
    }

    /// 编辑页的 d 只对「已存在的行」生效：切过形态留下的旧光标可能指向不存在
    /// 的行，按 d 什么都不该发生（更不能因此把表单标成有改动）
    #[tokio::test]
    async fn mcp_row_delete_only_touches_existing_rows() {
        let mut app = mcp_app().await;
        app.config_form.mcp_servers = vec![stdio_server("s")];
        app.config_form.stage = ConfigStage::McpEdit;
        app.config_form.list_row = ListRow::Mcp(0);
        app.config_form.mcp_field = McpField::Row(McpList::Env, 3);
        app.config_form.dirty = false;

        app.handle_key(key(KeyCode::Char('d')));
        assert!(app.config_form.mcp_servers[0].env.is_empty());
        assert!(!app.config_form.dirty, "没有行可删就不算改动");
        assert_eq!(
            app.config_form.mcp_field,
            McpField::Row(McpList::Env, 3),
            "光标也不该被挪走"
        );
    }

    /// a 在当前列表尾部直接加一行并进编辑态（不必先把光标搬到「＋ 添加」行）；
    /// 「＋ 添加」行仍照旧可用，两条入口落到同一个建行动作
    #[tokio::test]
    async fn a_appends_a_row_to_the_list_under_the_cursor() {
        let mut app = mcp_app().await;
        app.config_form.mcp_servers = vec![McpServerForm {
            name: "s".into(),
            command: "npx".into(),
            env: vec!["A=1".into()],
            ..McpServerForm::new(McpShape::Stdio)
        }];
        app.config_form.stage = ConfigStage::McpEdit;
        app.config_form.list_row = ListRow::Mcp(0);

        // 光标在命令行：a 加的是参数（stdio 的第一节）
        app.config_form.mcp_field = McpField::Command;
        app.handle_key(key(KeyCode::Char('a')));
        assert_eq!(app.config_form.mcp_field, McpField::Row(McpList::Args, 0));
        assert_eq!(
            app.config_form
                .editing
                .as_ref()
                .map(|buf| buf.text.as_str()),
            Some("")
        );
        type_text(&mut app, "-y");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.config_form.mcp_servers[0].args, vec!["-y"]);

        // 光标在环境变量行：a 追加到同一节的末尾
        app.config_form.mcp_field = McpField::Row(McpList::Env, 0);
        app.handle_key(key(KeyCode::Char('a')));
        assert_eq!(app.config_form.mcp_field, McpField::Row(McpList::Env, 1));
        type_text(&mut app, "B=2");
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.config_form.mcp_servers[0].env, vec!["A=1", "B=2"]);

        // 「＋ 添加」行仍是同一条路
        app.config_form.mcp_field = McpField::Add(McpList::Env);
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.config_form.mcp_field, McpField::Row(McpList::Env, 2));
        assert_eq!(app.config_form.mcp_servers[0].env.len(), 3);
    }

    /// Ctrl+S 与 s 等效：编辑态里也存得掉（先把眼前这格确认，再存）——
    /// 终端里 Ctrl+S 常被流控吃掉，所以 s 是主路径，两条都得通
    #[tokio::test]
    async fn ctrl_s_saves_from_the_edit_page_and_commits_the_buffer() {
        use crate::app::async_ops::BackendCommand;

        let mut app = mcp_app().await;
        app.config_form.mcp_servers = vec![stdio_server("s")];
        app.config_form.stage = ConfigStage::McpEdit;
        app.config_form.list_row = ListRow::Mcp(0);
        app.config_form.mcp_field = McpField::Name;
        app.drain_backend_commands();

        // 正在改名时按 Ctrl+S：眼前的输入先落进表单，再发保存请求
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(ctrl('u'));
        type_text(&mut app, "gh");
        app.handle_key(ctrl('s'));
        assert_eq!(app.config_form.mcp_servers[0].name, "gh");
        assert_eq!(app.config_form.message.as_deref(), Some("正在保存…"));
        let commands = app.drain_backend_commands();
        assert!(
            commands.iter().any(|envelope| matches!(
                envelope.command,
                BackendCommand::WriteAgentConfig { .. }
            )),
            "Ctrl+S 要真的发保存请求"
        );

        // 导航态的裸 s 是同一个动作
        app.handle_key(key(KeyCode::Char('s')));
        let commands = app.drain_backend_commands();
        assert!(
            commands.iter().any(|envelope| matches!(
                envelope.command,
                BackendCommand::WriteAgentConfig { .. }
            )),
            "s 也要发保存请求"
        );
    }

    // ─── 字段编辑的光标 ─────────────────────────────────────

    /// 编辑态的光标能走进文本中间：←→ Home End 移动、字符插在光标处、Backspace /
    /// Delete 各删一侧，确认后写回的是改过的值
    #[tokio::test]
    async fn field_edit_moves_the_caret_into_the_text_and_edits_there() {
        let mut app = mcp_app().await;
        app.config_form.list_row = ListRow::Provider(0);
        app.config_form.stage = ConfigStage::Edit;
        app.config_form.field = FieldRow::Name;
        // Enter 进编辑态：缓冲带着当前值「DeepSeek」，光标在尾
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(
            app.config_form.editing.as_ref().map(|buf| buf.cursor),
            Some("DeepSeek".len())
        );
        // ← 三次停在 S 之后，插入 X
        for _ in 0..3 {
            app.handle_key(key(KeyCode::Left));
        }
        app.handle_key(key(KeyCode::Char('X')));
        assert_eq!(
            app.config_form
                .editing
                .as_ref()
                .map(|buf| buf.text.as_str()),
            Some("DeepSXeek")
        );
        // Home 到行首，Delete 删掉 D
        app.handle_key(key(KeyCode::Home));
        app.handle_key(key(KeyCode::Delete));
        // End 到行尾，Backspace 删掉 k
        app.handle_key(key(KeyCode::End));
        app.handle_key(key(KeyCode::Backspace));
        // Enter 确认：写回显示名
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.config_form.endpoints[0].name, "eepSXee");
        assert!(app.config_form.dirty);
        assert!(app.config_form.editing.is_none(), "确认后退出编辑态");
    }

    /// 工具更新行走 ←→ 在两档间切换，保存时写回档位名
    #[tokio::test]
    async fn tool_updates_row_cycles_with_arrows() {
        let mut app = mcp_app().await;
        app.config_form.list_row = ListRow::Provider(0);
        app.config_form.stage = ConfigStage::Edit;
        app.config_form.field = FieldRow::ModelToolUpdates(0);
        app.handle_key(key(KeyCode::Right));
        assert_eq!(
            app.config_form.endpoints[0].models[0].tool_updates,
            "addition_only"
        );
        app.handle_key(key(KeyCode::Left));
        assert_eq!(app.config_form.endpoints[0].models[0].tool_updates, "none");
        let payload = to_json(&app.config_form).expect("默认档位能保存");
        assert_eq!(
            payload["endpoints"][0]["models"][0]["capabilities"]["tool_updates"],
            serde_json::json!("none")
        );
    }

    /// 中文按字移动：← 退一个汉字（不是半个字节），退格删整个字，光标始终落在
    /// 字符边界上
    #[tokio::test]
    async fn field_edit_moves_by_character_for_chinese_text() {
        let mut app = mcp_app().await;
        app.config_form.list_row = ListRow::Provider(0);
        app.config_form.stage = ConfigStage::Edit;
        app.config_form.field = FieldRow::Name;
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(ctrl('u')); // 清空
        type_text(&mut app, "模型配置");
        app.handle_key(key(KeyCode::Left));
        app.handle_key(key(KeyCode::Left));
        {
            let buf = app.config_form.editing.as_ref().expect("仍在编辑态");
            assert_eq!(buf.cursor, "模型".len(), "光标停在「配」之前");
            assert!(buf.text.is_char_boundary(buf.cursor));
        }
        app.handle_key(key(KeyCode::Backspace));
        assert_eq!(
            app.config_form
                .editing
                .as_ref()
                .map(|buf| buf.text.as_str()),
            Some("模配置"),
            "退格删掉整个「型」"
        );
    }

    /// Ctrl+A / Ctrl+E 是行首 / 行尾（与主输入框同一套习惯）；带修饰键的字符不进
    /// 文本（否则 Ctrl+D 会在字段里多出一个 d）
    #[tokio::test]
    async fn field_edit_jumps_to_ends_with_ctrl_a_and_e_and_ignores_modified_chars() {
        let mut app = mcp_app().await;
        app.config_form.list_row = ListRow::Provider(0);
        app.config_form.stage = ConfigStage::Edit;
        app.config_form.field = FieldRow::Name;
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(ctrl('a'));
        assert_eq!(
            app.config_form.editing.as_ref().map(|buf| buf.cursor),
            Some(0),
            "Ctrl+A 到行首"
        );
        app.handle_key(ctrl('e'));
        assert_eq!(
            app.config_form.editing.as_ref().map(|buf| buf.cursor),
            Some("DeepSeek".len()),
            "Ctrl+E 到行尾"
        );
        app.handle_key(ctrl('d'));
        assert_eq!(
            app.config_form
                .editing
                .as_ref()
                .map(|buf| buf.text.as_str()),
            Some("DeepSeek"),
            "Ctrl+D 不是文本"
        );
    }

    /// 粘贴落在光标处（不是追加到末尾），换行压成空格
    #[tokio::test]
    async fn paste_lands_at_the_caret_inside_the_field() {
        let mut app = mcp_app().await;
        app.config_form.list_row = ListRow::Provider(0);
        app.config_form.stage = ConfigStage::Edit;
        app.config_form.field = FieldRow::Name;
        app.handle_key(key(KeyCode::Enter));
        app.handle_key(key(KeyCode::Home));
        app.handle_paste("新名字\n第二行");
        assert_eq!(
            app.config_form
                .editing
                .as_ref()
                .map(|buf| buf.text.as_str()),
            Some("新名字 第二行DeepSeek")
        );
        assert_eq!(
            app.config_form.editing.as_ref().map(|buf| buf.cursor),
            Some("新名字 第二行".len()),
            "光标停在贴进来的内容之后"
        );
    }
}
