//! 工具的模型可见规格与所属应用。

use crate::agent::tools::tool_source::ToolSource;
use crate::model::ToolDef;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SourceStatus {
    Ready,
    NeedsConfig,
}

impl SourceStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::NeedsConfig => "NeedsConfig",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolOperationView {
    pub name: String,
    pub overview: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceView {
    pub id: ToolSource,
    pub title: String,
    pub overview: String,
    pub status: SourceStatus,
    pub detail: Option<String>,
    pub operations: Vec<ToolOperationView>,
}
/// 注册时生成一次，后续目录、渐进披露和模型调用契约都从这份规格投影。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub overview: String,
    pub description: String,
    pub input_schema: serde_json::Value,
    pub usage: String,
}

impl ToolSpec {
    pub fn from_parts(
        name: &str,
        description: &str,
        input_schema: serde_json::Value,
        usage: &str,
    ) -> Self {
        Self {
            name: name.to_string(),
            overview: first_sentence(description),
            description: description.to_string(),
            input_schema,
            usage: usage.to_string(),
        }
    }

    pub fn model_def(&self) -> ToolDef {
        ToolDef {
            name: self.name.clone(),
            description: self.description.clone(),
            input_schema: self.input_schema.clone(),
        }
    }

    /// 这份规格作为工具声明进请求时占多少 token，与上下文计量的 estimate_tool
    /// 同一把尺子（同一份序列化形状）
    pub fn estimate_tokens(&self) -> u32 {
        crate::agent::estimate::estimate_tool_parts(
            &self.name,
            &self.description,
            &self.input_schema,
        )
    }
}

fn first_sentence(text: &str) -> String {
    let text = text.trim();
    let end = text
        .char_indices()
        .find(|(_, ch)| matches!(ch, '\n' | '.' | '。'))
        .map(|(i, ch)| i + ch.len_utf8())
        .unwrap_or(text.len());
    text[..end].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_sentence_respects_utf8_boundaries() {
        assert_eq!(first_sentence("读取文件。后续说明"), "读取文件。");
        assert_eq!(first_sentence("Read a file.\nMore"), "Read a file.");
    }
}
