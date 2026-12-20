//! 独立使用的入口：按使用者的意图装一个 agent，再一句话问一句话答。
//!
//! 想自己控制每一步的人（换记录器、自己读事件流、派子 agent）走 standalone 取一份
//! 默认组件集、改字段，再 create_agent；这里只把最常见的几项收成链式写法：模型、
//! 端点、工具、系统提示、预算、目录

use std::path::{Path, PathBuf};

use tokio_util::sync::CancellationToken;
use wem_agent_core::agent::runtime::{Agent, ContextPolicy};

use crate::agent::assembly::create_agent::{AgentIdentity, create_agent};
use crate::agent::assembly::standalone::standalone;
use crate::agent::catalog::EndpointInfo;
use crate::agent::config::AgentConfig;

/// 按使用者的意图装一个 agent：模型名必给，其余按需
pub struct AgentBuilder {
    model: String,
    endpoints: Vec<EndpointInfo>,
    tools: Vec<String>,
    system_prompt: Option<String>,
    budget_tokens: Option<u64>,
    working_dir: Option<PathBuf>,
}

impl AgentBuilder {
    pub fn new(model: &str) -> Self {
        Self {
            model: model.to_string(),
            endpoints: Vec::new(),
            tools: Vec::new(),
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

    /// 工具白名单（规范名，别名按注册表归一）。不调 = 全部内置工具
    pub fn tools(mut self, names: &[&str]) -> Self {
        self.tools = names.iter().map(|name| name.to_string()).collect();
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

    /// 装好：端点 → 目录快照 → 独立默认组件集 → create_agent。
    /// 工具名不认识当场拒并列出可用的，不静默少一个。
    /// data_root 是产物（工具超大输出的落盘文件）的落点，由调用方给
    pub fn build(self, data_root: &Path) -> Result<Agent, String> {
        let components = standalone(&self.model, self.endpoints, data_root)?;
        // 归一会把注册表里没有的名字直接丢掉：先逐个查，丢了的当场点名
        let unknown: Vec<String> = self
            .tools
            .iter()
            .filter(|name| {
                components
                    .tools
                    .canonicalize_names(std::slice::from_ref(*name))
                    .is_empty()
            })
            .cloned()
            .collect();
        if !unknown.is_empty() {
            let available = components.tools.all_names();
            return Err(format!(
                "工具名不认识：{}；可用的有：{}",
                unknown
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join("、"),
                available.join("、")
            ));
        }
        let tools = components.tools.canonicalize_names(&self.tools);
        let config = AgentConfig {
            model: self.model,
            allowed_tools: tools,
            system_prompt_override: self.system_prompt,
            budget_tokens: self.budget_tokens,
            working_dir: self.working_dir.unwrap_or_else(current_dir),
            ..AgentConfig::default()
        };
        Ok(create_agent(
            &config,
            AgentIdentity {
                id: "main".into(),
                agent_key: None,
                initial_context: Vec::new(),
                user_context: Default::default(),
                scope_cancel: CancellationToken::new(),
                // 独立使用不查目录拿出生窗口：第一步组装前循环按解析出的模型重设额度，
                // 出生值用不上；额度不限、策略默认
                context_max_tokens: None,
                window: None,
                global_policy: ContextPolicy::default(),
            },
            components,
        ))
    }
}

fn current_dir() -> PathBuf {
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}
