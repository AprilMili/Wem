//! 配置表单里 MCP server 的行：形态、三个列表节、编辑页的字段顺序。

use std::collections::HashMap;

use serde_json::{Value, json};

/// MCP server 的形态，与 McpServerConfig 的判定同一口径：url 有值就是 HTTP，
/// 否则是 stdio 的子进程（command / args / env）
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpShape {
    Stdio,
    Http,
}

impl McpShape {
    /// 全部形态（新增时的选择层照这个顺序列）
    pub const ALL: [Self; 2] = [Self::Stdio, Self::Http];

    pub fn label(self) -> &'static str {
        match self {
            Self::Stdio => "stdio",
            Self::Http => "http",
        }
    }

    /// 选择层回填：候选是 label 字符串，认不出来的当作没选（不猜）
    pub(super) fn from_label(label: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|shape| shape.label() == label)
    }

    /// ←→ 切换。只有两个形态，两个方向都是「切到另一个」
    pub(super) fn toggled(self) -> Self {
        match self {
            Self::Stdio => Self::Http,
            Self::Http => Self::Stdio,
        }
    }
}

/// MCP 编辑页里的列表节。三节的行都是一个文本位，区别只在落盘时写进哪个
/// 字段：参数原样一条一行，环境变量与请求头按 KEY=VALUE 拆成 map
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpList {
    Args,
    Env,
    Headers,
}

/// 列表节的显示名（编辑页标签、添加行、错误信息共用一份）
pub fn mcp_list_label(which: McpList) -> &'static str {
    match which {
        McpList::Args => "参数",
        McpList::Env => "环境变量",
        McpList::Headers => "请求头",
    }
}

/// MCP 编辑页的字段行。列表节按形态出现（stdio：命令 + 参数 + 环境变量；
/// HTTP：地址 + 请求头），顺序由 mcp_fields 展开——导航与渲染都读它，不各
/// 写一张映射表
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpField {
    Name,
    Shape,
    Command,
    Url,
    /// 某一节的第几行
    Row(McpList, usize),
    /// 某一节末尾的「＋ 添加」行
    Add(McpList),
}

/// 编辑页的字段顺序：名字、形态、命令或地址，再逐节列出行与「＋ 添加」。
/// 空列表也有一个添加行——它是这一节唯一的落点
pub fn mcp_fields(form: &McpServerForm) -> Vec<McpField> {
    let mut out = vec![McpField::Name, McpField::Shape];
    let push_list = |out: &mut Vec<McpField>, which: McpList, len: usize| {
        out.extend((0..len).map(|i| McpField::Row(which, i)));
        out.push(McpField::Add(which));
    };
    match form.shape {
        McpShape::Stdio => {
            out.push(McpField::Command);
            push_list(&mut out, McpList::Args, form.args.len());
            push_list(&mut out, McpList::Env, form.env.len());
        }
        McpShape::Http => {
            out.push(McpField::Url);
            push_list(&mut out, McpList::Headers, form.headers.len());
        }
    }
    out
}

/// 单个 MCP server 的表单视图。三个列表都是「一行一个文本」：参数原样一行
/// 一条，环境变量与请求头一行一条 KEY=VALUE（配置里是 map，落盘时才拆）
#[derive(Debug, Clone, PartialEq)]
pub struct McpServerForm {
    pub name: String,
    pub shape: McpShape,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<String>,
    pub url: String,
    pub headers: Vec<String>,
}

impl McpServerForm {
    /// 空白 server：形态定下，字段留给编辑页填
    pub fn new(shape: McpShape) -> Self {
        Self {
            name: String::new(),
            shape,
            command: String::new(),
            args: Vec::new(),
            env: Vec::new(),
            url: String::new(),
            headers: Vec::new(),
        }
    }

    /// 列表页的「连什么」：stdio 是命令带参数，HTTP 是地址
    pub fn endpoint(&self) -> String {
        match self.shape {
            McpShape::Stdio => {
                let mut parts = vec![self.command.clone()];
                parts.extend(self.args.iter().cloned());
                parts.join(" ")
            }
            McpShape::Http => self.url.clone(),
        }
    }

    pub(super) fn list(&self, which: McpList) -> &[String] {
        match which {
            McpList::Args => &self.args,
            McpList::Env => &self.env,
            McpList::Headers => &self.headers,
        }
    }

    pub(super) fn list_mut(&mut self, which: McpList) -> &mut Vec<String> {
        match which {
            McpList::Args => &mut self.args,
            McpList::Env => &mut self.env,
            McpList::Headers => &mut self.headers,
        }
    }

    /// agent.config.read 里的一项 → 表单
    pub(super) fn from_json(value: &Value) -> Self {
        let lines = |key: &str| -> Vec<String> {
            value
                .get(key)
                .and_then(|v| v.as_object())
                .map(|map| {
                    map.iter()
                        .map(|(name, value)| {
                            format!("{name}={}", value.as_str().unwrap_or_default())
                        })
                        .collect()
                })
                .unwrap_or_default()
        };
        let url = value
            .get("url")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        Self {
            name: value
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            shape: if url.is_some() {
                McpShape::Http
            } else {
                McpShape::Stdio
            },
            command: value
                .get("command")
                .and_then(|v| v.as_str())
                .unwrap_or_default()
                .to_string(),
            args: value
                .get("args")
                .and_then(|v| v.as_array())
                .map(|args| {
                    args.iter()
                        .map(|arg| arg.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default(),
            env: lines("env"),
            url: url.unwrap_or_default(),
            headers: lines("headers"),
        }
    }

    /// 表单 → 配置里的一项。只写这个形态用得上的字段（stdio 不落 url，HTTP
    /// 不落 command / args / env），wem.json 里不留无意义的空节
    pub(super) fn to_json(&self) -> Result<Value, String> {
        let mut obj = serde_json::Map::new();
        obj.insert("name".into(), json!(self.name));
        match self.shape {
            McpShape::Stdio => {
                obj.insert("command".into(), json!(self.command));
                if !self.args.is_empty() {
                    obj.insert("args".into(), json!(self.args));
                }
                let env = self.pairs(&self.env, McpList::Env)?;
                if !env.is_empty() {
                    obj.insert("env".into(), json!(env));
                }
            }
            McpShape::Http => {
                obj.insert("url".into(), json!(self.url));
                let headers = self.pairs(&self.headers, McpList::Headers)?;
                if !headers.is_empty() {
                    obj.insert("headers".into(), json!(headers));
                }
            }
        }
        Ok(Value::Object(obj))
    }

    /// KEY=VALUE 行 → map。表达不出来的行在这里退回（缺 = / 键名为空 / 键重复），
    /// 一条都不静默丢掉：用户改完那一行再存
    fn pairs(&self, lines: &[String], which: McpList) -> Result<HashMap<String, String>, String> {
        let field = mcp_list_label(which);
        let mut map = HashMap::new();
        for line in lines {
            let Some((key, value)) = line.split_once('=') else {
                return Err(format!(
                    "MCP server '{}' 的{field}行要写成 KEY=VALUE：{line}",
                    self.name
                ));
            };
            let key = key.trim();
            if key.is_empty() {
                return Err(format!(
                    "MCP server '{}' 的{field}行缺少键名：{line}",
                    self.name
                ));
            }
            if map.insert(key.to_string(), value.to_string()).is_some() {
                return Err(format!(
                    "MCP server '{}' 的{field}重复了键 {key}",
                    self.name
                ));
            }
        }
        Ok(map)
    }
}

/// 一行 KEY=VALUE 的键名——只在这行的值被打码时返回（*** 开头 = daemon 没给
/// 原文）。这类行进编辑态只带键名：值那格原样回传会被 daemon 当成「没改动」
/// 整个还原回去，用户接着敲在打码值后面的新密钥就白敲了
pub(super) fn masked_row_key(line: &str) -> Option<String> {
    let (key, value) = line.split_once('=')?;
    value
        .starts_with(wem_protocol::settings::MASKED_KEY_PREFIX)
        .then(|| key.to_string())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::tests::agent_config_json;

    /// 编辑页的字段顺序按形态展开：stdio 有命令 / 参数 / 环境变量，HTTP 只有
    /// 地址 / 请求头
    #[test]
    fn mcp_fields_follow_shape() {
        let mut stdio = McpServerForm::new(McpShape::Stdio);
        stdio.args = vec!["-y".into()];
        stdio.env = vec!["K=V".into()];
        assert_eq!(
            mcp_fields(&stdio),
            vec![
                McpField::Name,
                McpField::Shape,
                McpField::Command,
                McpField::Row(McpList::Args, 0),
                McpField::Add(McpList::Args),
                McpField::Row(McpList::Env, 0),
                McpField::Add(McpList::Env),
            ]
        );
        assert_eq!(
            mcp_fields(&McpServerForm::new(McpShape::Http)),
            vec![
                McpField::Name,
                McpField::Shape,
                McpField::Url,
                McpField::Add(McpList::Headers),
            ]
        );
    }

    /// 配进来的 MCP server 原样读进表单、原样写回（顺序与两种形态都对）
    #[test]
    fn mcp_servers_roundtrip_through_the_form() {
        let agent = json!({
            "endpoints": [],
            "mcp_servers": [
                { "name": "local", "command": "npx", "args": ["-y", "srv"],
                  "env": { "TOKEN": "${T}" } },
                { "name": "hosted", "url": "https://mcp.example.com/mcp",
                  "headers": { "Authorization": "Bearer ${TOKEN}" }
                }
            ]
        });
        let form = crate::app::overlay::config_form::from_json(&agent);
        assert_eq!(form.mcp_servers[0].shape, McpShape::Stdio);
        assert_eq!(form.mcp_servers[0].args, vec!["-y", "srv"]);
        assert_eq!(form.mcp_servers[0].env, vec!["TOKEN=${T}"]);
        assert_eq!(form.mcp_servers[1].shape, McpShape::Http);
        assert_eq!(
            form.mcp_servers[1].headers,
            vec!["Authorization=Bearer ${TOKEN}"]
        );
        assert_eq!(
            crate::app::overlay::config_form::to_json(&form).expect("读进来的都能表达")["mcp_servers"],
            agent["mcp_servers"],
            "读进来再写回，两项一个字段都不变"
        );
    }

    /// 表达不出来的输入退回并说清怎么改，绝不静默丢掉那一行
    #[test]
    fn mcp_pair_line_without_equals_is_refused_not_dropped() {
        let mut form = crate::app::overlay::config_form::from_json(&agent_config_json());
        form.mcp_servers = vec![McpServerForm {
            name: "github".into(),
            command: "npx".into(),
            env: vec!["GITHUB_TOKEN".into()],
            ..McpServerForm::new(McpShape::Stdio)
        }];
        let error = crate::app::overlay::config_form::to_json(&form)
            .expect_err("缺 = 的行表达不出来，必须退回");
        assert!(error.contains("KEY=VALUE"), "错误要说清怎么写: {error}");
        assert!(error.contains("github"), "错误要点名哪个 server: {error}");
        assert_eq!(
            form.mcp_servers[0].env,
            vec!["GITHUB_TOKEN".to_string()],
            "退回时用户填的那行还在表单里"
        );
    }
}
