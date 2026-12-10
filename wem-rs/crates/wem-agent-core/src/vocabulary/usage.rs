//! 用量 —— 服务商对一次请求的回报，各协议的原始分量归一到这一处
//!
//! 这份形状属于 provider：由「供应商报什么字段」决定，不是接口层与内核共用的语言。
//! 线上那份是接口层自己的对象，由接入方投影；provider 不依赖接口层的用量类型，
//! 供应商加一个字段时只有投影需要跟着决定线上要不要。
//!
//! 字段口径（各 provider 在解析时归一到这里，消费方不按 provider 区分）：
//! - input_tokens：本次请求的完整 prompt token 数——包含命中缓存与写入
//!   缓存的部分（Anthropic 的 usage.input_tokens 不含这两项，解析时相加）
//! - cached_input_tokens：其中命中缓存的部分（input_tokens 的子集）
//! - cache_creation_input_tokens：其中写入缓存的部分（Anthropic 系）

use serde::{Deserialize, Serialize};

/// 服务商对一次模型调用的回报。与采样历史（wem_agent 的 UsageSamples）区分：
/// 这里只描述一次调用。
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub input_tokens: u32,
    pub output_tokens: u32,
    pub cached_input_tokens: u32,
    pub cache_creation_input_tokens: u32,
}

/// 有的兼容代理会返回空 usage 对象。把它当成真的 0，会用一个 0% 覆盖掉本来
/// 有效的本地占用估算。
pub fn has_any(usage: &Usage) -> bool {
    usage.input_tokens > 0
        || usage.output_tokens > 0
        || usage.cached_input_tokens > 0
        || usage.cache_creation_input_tokens > 0
}

/// 从 Anthropic 口径的原始分量构造：Anthropic 的 input_tokens 不含命中与
/// 写入缓存的部分，这里归一成「完整 prompt 数」——这是 Usage 的唯一
/// 口径，解析器一律经这里构造，别在外面各自相加
pub fn from_anthropic_parts(
    raw_input_tokens: u32,
    cached_input_tokens: u32,
    cache_creation_input_tokens: u32,
    output_tokens: u32,
) -> Usage {
    Usage {
        input_tokens: raw_input_tokens
            .saturating_add(cached_input_tokens)
            .saturating_add(cache_creation_input_tokens),
        output_tokens,
        cached_input_tokens,
        cache_creation_input_tokens,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn anthropic_parts_fold_cache_into_input() {
        assert_eq!(
            from_anthropic_parts(10, 1_000, 200, 7),
            Usage {
                input_tokens: 1_210,
                output_tokens: 7,
                cached_input_tokens: 1_000,
                cache_creation_input_tokens: 200,
            }
        );
    }

    #[test]
    fn empty_usage_reports_nothing() {
        assert!(!has_any(&Usage {
            input_tokens: 0,
            output_tokens: 0,
            cached_input_tokens: 0,
            cache_creation_input_tokens: 0,
        }));
        assert!(has_any(&from_anthropic_parts(0, 0, 0, 1)));
    }
}
