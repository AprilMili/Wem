//! 模型清单：可路由的名字、默认是哪个，以及从服务商现拉的名单。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// 模型清单条目（`<端点 id>/<模型>`）的模型部分：端点 id 不含 `/`，按第一个 `/`
/// 切开取后半；没有 `/` 的串原样返回
pub fn model_part(entry: &str) -> &str {
    entry.split_once('/').map_or(entry, |(_, model)| model)
}

/// agent.model.list 的返回：客户端模型下拉的数据源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ModelListView {
    /// 可路由的模型选择串（`<端点 id>/<模型>`；客户端直接显示它，选中后原样发回）
    pub models: Vec<String>,
    /// 这一版的默认选择（`<端点或路由>/<模型>`；没配时是第一条已注册模型的名字）
    pub model: String,
}

/// agent.endpoint.models 的返回：配置界面按表单当前值探测回来的名单
///（拉取成功即说明地址和 key 都配对了）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ProviderModelsView {
    pub models: Vec<String>,
}
