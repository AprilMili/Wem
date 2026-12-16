//! 模型与它的能力声明。
//!
//! 「模型」是路由、窗口、截断与能力的共同主语：一个模型名 + 它被声明出来的能力。
//! 能力整份给全（缺就报错，不给默认值）——「没声明」不许冒充成某一档默认能力。

/// 一个模型的能力声明
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ModelCapabilities {
    /// 上下文窗口（token）：组装、压缩与截断都按它算
    pub context_window: u32,
    /// 单次最大输出（token）
    pub max_output: u32,
    /// 能接收的输入模态
    pub input: ModelInput,
    /// 是否支持推理 / 思考
    pub reasoning: bool,
    /// 支持的思考档位（空 = 这个模型不开放档位选择）
    pub thinking_levels: Vec<String>,
    /// 价格（每百万 token 的计费单位；0 = 未声明或免费）
    pub cost: ModelCost,
}

/// 模型能接收的输入模态
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ModelInput {
    pub text: bool,
    pub image: bool,
}

/// 一次调用的价格表（每百万 token）
#[derive(Debug, Clone, Copy, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct ModelCost {
    pub input_per_million: f64,
    pub output_per_million: f64,
}
