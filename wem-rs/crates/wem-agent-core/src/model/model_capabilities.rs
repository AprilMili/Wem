//! 模型与它的能力声明。
//!
//! 「模型」是路由、窗口、截断与能力的共同主语：一个模型名 + 它被声明出来的能力。
//! 能力整份给全（缺就报错，不给默认值）——「没声明」不许冒充成某一档默认能力。

use serde::{Deserialize, Serialize};

use super::endpoint_config::ThinkingLevel;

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
}
