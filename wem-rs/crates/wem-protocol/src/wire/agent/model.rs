//! 模型清单：可路由的名字、默认是哪个，以及从服务商现拉的名单。

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::settings::ThinkingLevelConfig;

/// 模型清单条目（`<端点 id>/<模型>`）的模型部分：端点 id 不含 `/`，按第一个 `/`
/// 切开取后半；没有 `/` 的串原样返回
pub fn model_part(entry: &str) -> &str {
    entry.split_once('/').map_or(entry, |(_, model)| model)
}

/// 模型清单的一条：选择串 + 这个模型能选的思考档
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ModelEntryView {
    /// 选择串 `<端点 id>/<模型>`（客户端直接显示它，选中后原样发回）
    pub model: String,
    /// 这个模型能选的思考档：关闭恒在排头，加上声明支持的（不思考的模型只有 off）
    pub thinking_levels: Vec<ThinkingLevelConfig>,
    /// 会话跟随下层时这个模型的生效档：模型默认 > 端点默认 > 全局默认，已按支持集
    /// 夹取（/model 浮层上「不设会话档会落哪一档」就是它）
    pub thinking: ThinkingLevelConfig,
}

/// agent.model.list 的返回：客户端模型下拉 / /model 浮层的数据源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ModelListView {
    /// 可路由的模型，按选择串的字典序排（大小写不敏感）
    pub models: Vec<ModelEntryView>,
    /// 这一版的默认选择（`<端点或路由>/<模型>`；没配时是第一条已注册模型的名字）
    pub model: String,
}

/// agent.endpoint.models 的返回：配置界面按表单当前值探测回来的名单
///（拉取成功即说明地址和 key 都配对了）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct ProviderModelsView {
    pub models: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::{ModelEntryView, ModelListView};
    use crate::settings::ThinkingLevelConfig;
    use serde_json::json;

    /// 清单每条的线上形状：选择串、能选的档、跟随下层时的生效档
    #[test]
    fn model_list_entries_carry_the_thinking_choices_and_the_fallback_level() {
        let list = ModelListView {
            models: vec![ModelEntryView {
                model: "qwen/qwen4".into(),
                thinking_levels: vec![ThinkingLevelConfig::Off],
                thinking: ThinkingLevelConfig::Off,
            }],
            model: "qwen/qwen4".into(),
        };
        assert_eq!(
            serde_json::to_value(list).expect("可序列化"),
            json!({
                "models": [
                    { "model": "qwen/qwen4", "thinking_levels": ["off"], "thinking": "off" }
                ],
                "model": "qwen/qwen4",
            })
        );
    }
}
