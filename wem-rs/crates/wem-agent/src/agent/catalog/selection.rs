//! 模型选择：`[agent].model` 与 `[agent].compaction.model` 解析出来的是什么。
//!
//! 写法怎么读成选择只有一份，在 `Catalog::parse_selection`：它要查端点声明、路由表与
//! 模型名，这些都在目录里。这里只放选择的形状。

/// 解析后的选择：走哪一路 + 用哪个模型
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelSelection {
    pub path: ModelSelectionPath,
    /// 声明的模型名（首选条目原样的那个，带 `[1M]` 这类标注；解析时已经确认有人声明）
    pub model: String,
}

/// 左边那一半指的是什么
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelSelectionPath {
    /// `[routes.<name>]`：包住一串端点，按顺序试
    Route(String),
    /// 端点 id：固定那一家
    Endpoint(String),
}
