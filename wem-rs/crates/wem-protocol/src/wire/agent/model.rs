//! 模型清单：可路由的名字、默认是哪个，以及从服务商现拉的名单。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// agent.model.list 的返回：客户端模型下拉的数据源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ModelListView {
    /// 可路由的模型名（所有供应商的能力声明里出现过的）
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
