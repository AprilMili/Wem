//! /config 表单的后台请求（impl App）：ui 线程只提交，结果由 async_ops 回填。

use std::collections::HashMap;

use serde_json::{Value, json};

use crate::app::App;

use super::form_state::{ConfigStage, ListRow, ValidationError};
use super::json::{from_json, to_json};

impl App {
    /// 打开表单：先读配置，再读 MCP 失败原因——两件事互不依赖，各走各的命令
    pub(crate) fn request_open_config_form(&mut self) {
        let _ = self.request_backend(crate::app::async_ops::BackendCommand::ReadAgentConfig);
        self.request_mcp_status();
    }

    /// 拉 MCP 失败原因（agent.mcp.status，只读）。打开表单时与保存成功后各拉
    /// 一次：列表里显示的就是 daemon 眼里此刻的真实状态
    pub(crate) fn request_mcp_status(&mut self) {
        let _ = self.request_backend(crate::app::async_ops::BackendCommand::ReadMcpFailures);
    }

    pub(crate) fn request_config_save(&mut self) {
        if let Err(e) = self.config_form.validate() {
            // 指到那一行：列表页落到出问题的 provider / 默认模型，编辑页再落到
            // 出问题的字段——不然「缺关键字段」四个字说完，用户不知道改哪
            let ValidationError {
                message,
                list_row,
                field,
            } = e;
            self.config_form.list_row = list_row;
            self.config_form.field = field;
            self.config_form.stage = match list_row {
                ListRow::Provider(_) => ConfigStage::Edit,
                _ => ConfigStage::List,
            };
            self.config_form.message = Some(format!("✗ 保存失败：{message}"));
            return;
        }
        // 表达不出来的输入（MCP 的 KEY=VALUE 行）在这里退回：一个字都不丢，
        // 用户改完那一行再存
        let payload = match to_json(&self.config_form) {
            Ok(payload) => payload,
            Err(e) => {
                self.config_form.message = Some(format!("✗ 保存失败：{e}"));
                return;
            }
        };
        let old_default = self.config_form.model.clone();
        let session_id = self.agent.session_id.clone();
        let _ = self.request_backend(crate::app::async_ops::BackendCommand::WriteAgentConfig {
            session_id,
            agent: payload,
            old_default,
        });
        // 请求期间若继续编辑，key handler 会把 dirty 重新置 true；保存回填据此
        // 不覆盖用户的新改动。
        self.config_form.dirty = false;
        self.config_form.message = Some("正在保存…".into());
    }

    pub(crate) fn request_provider_models(&mut self) {
        let pi = match self.config_form.list_row {
            ListRow::Provider(i) => i,
            ListRow::DefaultModel | ListRow::Mcp(_) | ListRow::AddMcp => return,
        };
        let Some(p) = self.config_form.endpoints.get(pi) else {
            return;
        };
        if p.id.trim().is_empty() || p.base_url.trim().is_empty() {
            self.config_form.message = Some("先填好标识和接口地址再拉取".into());
            return;
        }
        let payload = json!({
            "id": p.id,
            "protocol": p.protocol,
            "base_url": p.base_url,
            "api_key": p.api_key,
        });
        let _ = self.request_backend(crate::app::async_ops::BackendCommand::ProviderModels {
            provider: payload,
        });
        self.config_form.message = Some("正在从服务商拉取模型列表…".into());
    }

    pub(crate) fn apply_agent_config(&mut self, result: Result<Value, String>) {
        match result {
            Ok(agent) => {
                // MCP 失败原因是 daemon 的运行时状态，不随配置读回而清空
                //（两个请求并行，谁先到都不该抹掉另一个）
                let failures = std::mem::take(&mut self.config_form.mcp_failures);
                self.config_form = from_json(&agent);
                self.config_form.mcp_failures = failures;
                self.picker.open(crate::app::OverlayKind::Config);
            }
            Err(e) => self.main.chat.push_entry(crate::app::ChatEntry::Error {
                text: format!("读取模型配置失败: {e}"),
            }),
        }
    }

    /// MCP 失败原因回填（agent.mcp.status 只列没连上的 server，连上的从表里消失）
    pub(crate) fn apply_mcp_failures(&mut self, result: Result<HashMap<String, String>, String>) {
        match result {
            Ok(failures) => self.config_form.mcp_failures = failures,
            // 读不到状态只是「不知道为什么不连」，不能当成「都没问题」：说清是
            // 读失败，旧的失败原因也不当成本次的事实
            Err(e) => {
                self.config_form.mcp_failures.clear();
                self.config_form.message = Some(format!("✗ 读取 MCP 状态失败：{e}"));
            }
        }
    }

    pub(crate) fn apply_saved_config(
        &mut self,
        write: Result<(), String>,
        refreshed: Option<Value>,
        models: Option<Vec<wem_protocol::wire::agent::model::ModelEntryView>>,
        switched: Option<(String, Result<(), String>)>,
    ) {
        if let Err(e) = write {
            self.config_form.dirty = true;
            self.config_form.message = Some(format!("✗ 保存失败：{e}"));
            return;
        }
        // 保存成功 = daemon 已热重载，但 MCP 对齐在后台跑（写路径不等它连上），
        // 这里拉到的是上一轮对齐的结果；对齐跑完按 r 再拉一次
        self.request_mcp_status();
        let edited_after_request = self.config_form.dirty;
        if !edited_after_request {
            self.config_form.dirty = false;
            self.config_form.exit_armed = false;
            self.config_form.message = Some("✓ 已保存 · 热重载正在连（模型下一步生效）".into());
        }
        if let Some(agent) = refreshed
            && !edited_after_request
        {
            let stage = self.config_form.stage;
            let list_row = self.config_form.list_row;
            let field = self.config_form.field;
            let mcp_field = self.config_form.mcp_field;
            let mcp_failures = std::mem::take(&mut self.config_form.mcp_failures);
            let message = self.config_form.message.clone();
            let dirty = self.config_form.dirty;
            let exit_armed = self.config_form.exit_armed;
            self.config_form = from_json(&agent);
            self.config_form.message = message;
            self.config_form.dirty = dirty;
            self.config_form.exit_armed = exit_armed;
            self.config_form.mcp_failures = mcp_failures;
            self.config_form.stage = stage;
            self.config_form.list_row = match list_row {
                row @ ListRow::DefaultModel => row,
                ListRow::Provider(i) => {
                    ListRow::Provider(i.min(self.config_form.endpoints.len().saturating_sub(1)))
                }
                // MCP 节删空了就没有行可站：落到「＋ 新增 MCP server」
                ListRow::Mcp(i) => match self.config_form.mcp_servers.len() {
                    0 => ListRow::AddMcp,
                    n => ListRow::Mcp(i.min(n - 1)),
                },
                ListRow::AddMcp => ListRow::AddMcp,
            };
            self.config_form.field = field;
            self.config_form.mcp_field = mcp_field;
        }
        // 保存后回读的清单与打开 /model 的刷新走同一条路（self.agent.models 只在那里写）
        if let Some(models) = models {
            self.apply_model_list(Ok(models));
        }
        match switched {
            Some((model, Ok(()))) => {
                self.env.model = Some(self.model_reference(&model));
                self.config_form.message = Some(format!("✓ 已保存，模型已切换 → {model}"));
            }
            Some((_, Err(e))) => {
                self.config_form.message = Some(format!("✓ 已保存（但切换会话模型失败：{e}）"));
            }
            None => {}
        }
        if edited_after_request {
            self.config_form.message = Some("✓ 已保存（之后的表单修改尚未保存）".into());
        }
    }

    pub(crate) fn apply_provider_models(&mut self, result: Result<Vec<String>, String>) {
        if !self.picker.open
            || self.picker.kind != crate::app::OverlayKind::Config
            || self.config_form.stage != ConfigStage::Edit
        {
            return;
        }
        match result {
            Ok(models) => {
                self.config_form.pick_items = models;
                self.config_form.pick_selected = 0;
                self.config_form.pick_filter.clear();
                self.config_form.stage = ConfigStage::PickModel;
                self.config_form.message = None;
            }
            Err(e) => {
                self.config_form.message = Some(format!("✗ 拉取失败：{e}"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::OverlayKind;
    use crate::app::overlay::config_form::{McpServerForm, McpShape};
    use crate::tests::{agent_config_json, test_app};

    /// 已经停在 /config 表单上的 App（provider 用样例配置的那套）
    async fn mcp_app() -> App {
        let mut app = test_app().await;
        app.picker.open(OverlayKind::Config);
        app.config_form = from_json(&agent_config_json());
        app
    }

    /// daemon 的校验失败原样显示，且不丢用户已填内容（表单是唯一的输入现场）
    #[tokio::test]
    async fn daemon_rejection_is_shown_and_typed_content_survives() {
        let mut app = mcp_app().await;
        app.config_form.mcp_servers = vec![McpServerForm {
            name: "gh".into(),
            command: "npx".into(),
            env: vec!["TOKEN=${GH}".into()],
            ..McpServerForm::new(McpShape::Stdio)
        }];
        let typed = to_json(&app.config_form).expect("表单内容能表达");

        let reason = "MCP server 'gh' 既没有 url（HTTP 形态）也没有 command（stdio 形态）";
        app.apply_saved_config(Err(reason.to_string()), None, None, None);

        assert_eq!(
            app.config_form.message.as_deref(),
            Some(format!("✗ 保存失败：{reason}").as_str()),
            "daemon 给的原因要原样露出来"
        );
        assert_eq!(
            to_json(&app.config_form).expect("内容还在"),
            typed,
            "失败不动用户已填的内容"
        );
        assert!(app.config_form.dirty, "失败后仍算未保存");
    }

    /// 保存成功：提示热重载自己连上，并重新拉一次失败原因
    #[tokio::test]
    async fn save_success_refetches_mcp_failures() {
        use crate::app::async_ops::BackendCommand;

        let mut app = mcp_app().await;
        app.config_form.dirty = false;
        app.drain_backend_commands();
        app.apply_saved_config(Ok(()), None, None, None);

        assert_eq!(
            app.config_form.message.as_deref(),
            Some("✓ 已保存 · 热重载正在连（模型下一步生效）")
        );
        let commands = app.drain_backend_commands();
        assert!(
            commands
                .iter()
                .any(|envelope| matches!(envelope.command, BackendCommand::ReadMcpFailures)),
            "保存成功后要重新拉 agent.mcp.status"
        );
    }

    /// 失败原因回填后，列表只按名字显示仍然失败的那些
    #[tokio::test]
    async fn mcp_failures_land_in_the_form_and_clear_on_read_error() {
        let mut app = mcp_app().await;
        app.apply_mcp_failures(Ok([("github".to_string(), "spawn 失败".to_string())].into()));
        assert_eq!(
            app.config_form
                .mcp_failures
                .get("github")
                .map(String::as_str),
            Some("spawn 失败")
        );

        // 读不到状态不能说成「都没问题」：清空并明说读失败
        app.apply_mcp_failures(Err("连接不可用".into()));
        assert!(app.config_form.mcp_failures.is_empty());
        assert_eq!(
            app.config_form.message.as_deref(),
            Some("✗ 读取 MCP 状态失败：连接不可用")
        );
    }
}
