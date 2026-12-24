//! 模型与它的能力声明。
//!
//! 「模型」是路由、窗口、截断与能力的共同主语：一个模型名 + 它被声明出来的能力。
//! 能力整份给全（缺就报错，不给默认值）——「没声明」不许冒充成某一档默认能力。

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

// ─── 思考档位 ─────────────────────────────────────────────────

/// 思考档位，由低到高。线上与配置文件里写小写的线上名
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ThinkingLevel {
    Off,
    Low,
    Medium,
    High,
}

impl ThinkingLevel {
    /// 全部档位，由低到高。夹取按这个顺序从要的那一档往上找
    pub const ALL: [ThinkingLevel; 4] = [Self::Off, Self::Low, Self::Medium, Self::High];

    /// 线上的名字（= serde 名）。展示层要它，Responses 的 reasoning.effort 原样发它，
    /// 所以必须与序列化一致
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }
}

/// 模型是否支持动态工具更新，以及哪一档。默认 None（顶层恒为当前表，历史
/// ToolChange 只留文字提醒）；AdditionOnly 由 Responses 实现
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolUpdateSupport {
    #[default]
    None,
    AdditionOnly,
}

impl ToolUpdateSupport {
    pub fn is_none(&self) -> bool {
        matches!(self, Self::None)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::AdditionOnly => "addition_only",
        }
    }
}

/// 一个模型的能力声明
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCapabilities {
    /// 上下文窗口（token）：组装、压缩与截断都按它算
    pub context_window: u32,
    /// 单次最大输出（token）
    pub max_output: u32,
    /// 能接收的输入模态
    pub input: ModelInput,
    /// 支持的思考档：空 = 这个模型不思考。关闭（off）恒可选，不写在这张表里
    pub thinking_levels: Vec<ThinkingLevel>,
    /// 价格（每百万 token 的计费单位；0 = 未声明或免费）
    pub cost: ModelCost,
    /// 工具表变化怎么投影给模型；不写 = none
    #[serde(default, skip_serializing_if = "ToolUpdateSupport::is_none")]
    pub tool_updates: ToolUpdateSupport,
}

impl ModelCapabilities {
    /// 能选的档：关闭恒在排头，后面跟声明支持的。注册时保证表里没有 off、不重复，
    /// 这里直接接上
    pub fn thinking_choices(&self) -> Vec<ThinkingLevel> {
        std::iter::once(ThinkingLevel::Off)
            .chain(self.thinking_levels.iter().copied())
            .collect()
    }
}

/// 模型能接收的输入模态
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelInput {
    pub text: bool,
    pub image: bool,
}

/// 一次调用的价格表（每百万 token）
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelCost {
    pub input_per_million: f64,
    pub output_per_million: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 能选的档：关闭恒在排头，后面跟声明支持的；不思考的模型只有关闭
    #[test]
    fn thinking_choices_always_lead_with_off() {
        let none = ModelCapabilities {
            context_window: 1,
            max_output: 1,
            input: ModelInput {
                text: true,
                image: false,
            },
            thinking_levels: Vec::new(),
            cost: ModelCost::default(),
            tool_updates: ToolUpdateSupport::None,
        };
        assert_eq!(none.thinking_choices(), vec![ThinkingLevel::Off]);

        let some = ModelCapabilities {
            thinking_levels: vec![ThinkingLevel::Low, ThinkingLevel::High],
            ..none
        };
        assert_eq!(
            some.thinking_choices(),
            vec![ThinkingLevel::Off, ThinkingLevel::Low, ThinkingLevel::High]
        );
    }

    #[test]
    fn tool_updates_defaults_to_none_and_names_match_serde() {
        assert_eq!(ToolUpdateSupport::default(), ToolUpdateSupport::None);
        for value in [ToolUpdateSupport::None, ToolUpdateSupport::AdditionOnly] {
            assert_eq!(
                serde_json::to_value(value).unwrap(),
                serde_json::json!(value.as_str())
            );
        }
        assert_eq!(
            serde_json::from_str::<ToolUpdateSupport>("\"addition_only\"").unwrap(),
            ToolUpdateSupport::AdditionOnly
        );
    }

    /// as_str 与 serde 名必须逐字一致：Responses 把 as_str 原样发成 reasoning.effort
    #[test]
    fn thinking_level_names_match_serde() {
        for level in ThinkingLevel::ALL {
            assert_eq!(
                serde_json::to_value(level).unwrap(),
                serde_json::json!(level.as_str())
            );
        }
        assert_eq!(
            serde_json::from_str::<ThinkingLevel>("\"high\"").unwrap(),
            ThinkingLevel::High
        );
    }
}
