//! 独立使用的入口：按使用者的意图装一个 agent，再一句话问一句话答。
//!
//! 想自己控制每一步的人（换记录器、自己读事件流、派子 agent）走 standalone 取一份
//! 默认组件集、改字段，再直接构造 AgentProfile 调 Agent::assemble；这里只把最常见的
//! 几项收成链式写法：模型、端点、工具、系统提示、预算、目录

use std::path::{Path, PathBuf};

use tokio_util::sync::CancellationToken;
use wem_agent_core::agent::message::AgentMessage;
use wem_agent_core::agent::runtime::UserContext;
use wem_agent_core::agent::runtime::{
    Agent, DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS, STANDALONE_SCOPE_ID,
};

use crate::agent::assembly::birth_lists::check_registered;
use crate::agent::assembly::readiness::{birth_refusal, readiness, warn_findings};
use crate::agent::assembly::standalone::{standalone_catalog, standalone_components};
use crate::agent::catalog::EndpointInfo;
use crate::agent::config::{BirthRecord, SessionAgentSettings};

/// 按使用者的意图装一个 agent：模型名必给，其余按需
pub struct AgentBuilder {
    model: String,
    endpoints: Vec<EndpointInfo>,
    /// 工具名单：None = 全部内置工具
    tools: Option<Vec<String>>,
    system_prompt: Option<String>,
    budget_tokens: Option<u64>,
    working_dir: Option<PathBuf>,
}

impl AgentBuilder {
    pub fn new(model: &str) -> Self {
        Self {
            model: model.to_string(),
            endpoints: Vec::new(),
            tools: None,
            system_prompt: None,
            budget_tokens: None,
            working_dir: None,
        }
    }

    /// 模型所在的端点。独立使用没有配置文件，端点只能在这里给
    pub fn endpoint(mut self, endpoint: EndpointInfo) -> Self {
        self.endpoints.push(endpoint);
        self
    }

    /// 工具名单（规范名，别名按注册表归一）。不调 = 全部内置工具
    pub fn tools(mut self, names: &[&str]) -> Self {
        self.tools = Some(names.iter().map(|name| name.to_string()).collect());
        self
    }

    /// 系统提示里的身份段换成这段文字（None = 默认身份段）
    pub fn system_prompt(mut self, prompt: &str) -> Self {
        self.system_prompt = Some(prompt.to_string());
        self
    }

    /// 单次 Run 的 input+output 累计上限
    pub fn budget(mut self, tokens: u64) -> Self {
        self.budget_tokens = Some(tokens);
        self
    }

    /// 工作目录；不调 = 当前目录
    pub fn cwd(mut self, path: &Path) -> Self {
        self.working_dir = Some(path.to_path_buf());
        self
    }

    /// 装好：目录快照 → 独立默认组件集 → 出生检查（名单在册 + 装配自检）→ Agent::assemble。
    /// 工具名不认识当场拒并列出可用的，不静默少一个。
    /// data_root 是产物（工具超大输出的落盘文件）的落点，由调用方给
    pub fn build(self, data_root: &Path) -> Result<Agent, String> {
        let settings = SessionAgentSettings {
            model: self.model.clone(),
            ..SessionAgentSettings::default()
        };
        let snapshot = standalone_catalog(&self.model, self.endpoints)?;
        let components = standalone_components(snapshot.clone(), settings.clone(), data_root);
        // 不调 cwd = 当前目录（BirthRecord 的缺省）
        let mut birth = BirthRecord::default();
        birth.budget_tokens = self.budget_tokens;
        birth.system_prompt_override = self.system_prompt;
        // 名单原样出生：出生校验按别名表认名字，每步解析时归一成规范名
        birth.allowed_tools = self.tools;
        if let Some(working_dir) = self.working_dir {
            birth.working_dir = working_dir;
        }
        // 独立使用是按需出生：名单不在册、模型解不出来（自检里恒 Error）都当场拒，
        // 工作目录、凭据这些 Warning 只留痕
        let mut findings = Vec::new();
        check_registered(
            &components.tools,
            birth.allowed_tools.as_deref(),
            &birth.denied_tools,
            &mut findings,
        );
        findings.extend(readiness(
            &settings,
            &birth.working_dir,
            &components.tools,
            &snapshot,
        ));
        if let Some(error) = birth_refusal(&findings) {
            return Err(error);
        }
        warn_findings("main", &findings);
        Ok(Agent::assemble(
            components,
            wem_agent_core::agent::runtime::AgentProfile {
                id: "main".into(),
                agent_id: None,
                scope_id: STANDALONE_SCOPE_ID.to_string(),
                working_dir: birth.working_dir,
                budget_tokens: birth.budget_tokens,
                // 额度按每步解析出的模型窗口算，这里不限
                context_max_tokens: None,
                allowed_tools: birth.allowed_tools,
                denied_tools: birth.denied_tools,
                system_prompt_override: birth.system_prompt_override,
                // 工具声明预算用缺省
                tool_schema_budget_tokens: DEFAULT_TOOL_SCHEMA_BUDGET_TOKENS,
                user_context: UserContext::default(),
                initial_context: Vec::<AgentMessage>::new(),
                scope_cancel: CancellationToken::new(),
            },
        ))
    }
}
