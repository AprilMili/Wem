//! 流式输出的速率估计——header 的 tok/s 芯片。
//!
//! 量的是增量「到达」的快慢，不是匀速泵放字的快慢：泵按自己的节奏放字（基速
//! 每秒 180 字符、积压越多越快），放字速度说的是泵，不是模型。
//!
//! 估法：最近 RATE_WINDOW 内到达的增量折成 token，除以它们分布的这段时间。
//! 最近 RATE_IDLE 内没有新增量就不再报数（模型停下，或者已经说完）：芯片随之
//! 消失，不留一个不再动的旧数。

use std::time::{Duration, Instant};

/// 统计窗口。SSE 分片时密时疏（一片几百字、然后空一秒）：窗口太短，数字在 0 和
/// 几千之间跳；太长，跟不上模型中途的快慢变化
const RATE_WINDOW: Duration = Duration::from_secs(3);
/// 这么久没有新增量就算停了：再报的只会是旧数
const RATE_IDLE: Duration = Duration::from_secs(2);
/// 起步时的最短计时段：刚到第一片就除以几毫秒，一片几百字能算出上万 tok/s
const RATE_MIN_SPAN: Duration = Duration::from_secs(1);
/// 与内核 estimate_text_tokens 同一口径：ASCII 约 4 字符一个 token，非 ASCII（中文等）
/// 一字一个。TUI 不依赖内核（界面只认识接口层），这个数两边各写一份，下面的测试
/// 盯着两边估出的 token 数一致
const ASCII_CHARS_PER_TOKEN: f32 = 4.0;

/// 一段增量：到达时刻，与它的字符构成（折算成 token 时两类分开算）
#[derive(Debug, Clone, Copy)]
struct Sample {
    at: Instant,
    ascii_chars: u32,
    wide_chars: u32,
}

/// 每个会话视图一个（主对话与各子 agent 观察视图各记各的）
#[derive(Debug, Default)]
pub struct StreamRate {
    samples: Vec<Sample>,
}

impl StreamRate {
    /// 一段增量到达。空增量不记：记了会让芯片在没有任何输出时冒出来
    pub fn record(&mut self, text: &str, at: Instant) {
        let mut ascii_chars = 0u32;
        let mut wide_chars = 0u32;
        for c in text.chars() {
            if c.is_ascii() {
                ascii_chars += 1;
            } else {
                wide_chars += 1;
            }
        }
        if ascii_chars + wide_chars == 0 {
            return;
        }
        // 滑出窗口的样本不再参与计算，顺手清掉：逐字增量一次输出能攒上千条。
        // 样本按时间有序，第一条还在窗口里的就是新的队首；没东西滑出时是
        // 一次比对（每个增量都要走这里）
        let first_kept = self
            .samples
            .iter()
            .position(|sample| at.duration_since(sample.at) <= RATE_WINDOW)
            .unwrap_or(self.samples.len());
        self.samples.drain(..first_kept);
        self.samples.push(Sample {
            at,
            ascii_chars,
            wide_chars,
        });
    }

    /// 这条流不再在输出（落定、清空）：速率随之作废
    pub fn clear(&mut self) {
        self.samples.clear();
    }

    /// 此刻的输出速率（token/秒，向下取整）。最近 RATE_IDLE 没有增量、或者折出来
    /// 不足 1 token/秒时是 None——「0 tok/s」读起来像卡住，其实只是取整取没了
    pub fn tokens_per_second(&self, now: Instant) -> Option<u32> {
        let (tokens, span) = self.window(now)?;
        let per_second = (tokens as f32 / span.as_secs_f32()).floor() as u32;
        (per_second > 0).then_some(per_second)
    }

    /// 窗口内的增量折成多少 token、它们分布在多长时间里。没有正在到达的增量是 None
    fn window(&self, now: Instant) -> Option<(u32, Duration)> {
        let newest = *self.samples.last()?;
        if now.duration_since(newest.at) > RATE_IDLE {
            return None;
        }
        let mut ascii_chars = 0u32;
        let mut wide_chars = 0u32;
        let mut oldest = newest.at;
        for sample in self.samples.iter().rev() {
            if now.duration_since(sample.at) > RATE_WINDOW {
                break;
            }
            ascii_chars += sample.ascii_chars;
            wide_chars += sample.wide_chars;
            oldest = sample.at;
        }
        let tokens = (ascii_chars as f32 / ASCII_CHARS_PER_TOKEN + wide_chars as f32) as u32;
        Some((tokens, now.duration_since(oldest).max(RATE_MIN_SPAN)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(seconds: f64) -> Duration {
        Duration::from_secs_f64(seconds)
    }

    /// 速率 = 窗口内增量折成的 token ÷ 它们分布的时长；起步按最短一秒计，
    /// 单片大增量不会算出天文数字；首片滑出窗口后不再计入
    #[test]
    fn rate_is_the_recent_tokens_over_the_time_they_arrived_in() {
        let start = Instant::now();
        let mut rate = StreamRate::default();
        assert_eq!(rate.tokens_per_second(start), None, "没有增量就没有速率");

        // 400 个 ASCII 字符 = 100 token
        rate.record(&"x".repeat(400), start);
        assert_eq!(
            rate.tokens_per_second(start + secs(0.5)),
            Some(100),
            "起步不足一秒按一秒计"
        );
        assert_eq!(
            rate.tokens_per_second(start + secs(2.0)),
            Some(50),
            "100 token 摊在 2 秒上"
        );

        // 100 个汉字 = 100 token（一字一个）
        rate.record(&"中".repeat(100), start + secs(2.0));
        assert_eq!(
            rate.tokens_per_second(start + secs(3.0)),
            Some(66),
            "窗口内共 200 token，摊在 3 秒上"
        );
        assert_eq!(
            rate.tokens_per_second(start + secs(4.0)),
            Some(50),
            "首片已滑出窗口：只剩 100 token 摊在 2 秒上"
        );
    }

    /// 停了就消失：最后一片增量超过 RATE_IDLE 就不再报数；落定清空后不接着上一条流算
    #[test]
    fn rate_disappears_once_nothing_has_arrived_for_a_while() {
        let start = Instant::now();
        let mut rate = StreamRate::default();
        rate.record(&"x".repeat(400), start);
        assert_eq!(rate.tokens_per_second(start + RATE_IDLE), Some(50));
        assert_eq!(
            rate.tokens_per_second(start + RATE_IDLE + Duration::from_millis(1)),
            None,
            "停了就不留旧数"
        );

        rate.clear();
        rate.record(&"y".repeat(400), start + secs(10.0));
        assert_eq!(
            rate.window(start + secs(10.5)),
            Some((100, Duration::from_secs(1))),
            "清空后只剩新流的样本"
        );
    }

    /// 不足 1 token/秒不显示 0；空增量不记
    #[test]
    fn a_rate_below_one_token_per_second_is_not_shown_as_zero() {
        let start = Instant::now();
        let mut rate = StreamRate::default();
        rate.record("x", start);
        rate.record("", start);
        assert_eq!(rate.samples.len(), 1, "空增量不记");
        assert_eq!(
            rate.tokens_per_second(start + secs(2.0)),
            None,
            "0.25 token 摊在 2 秒上取整是 0：不显示"
        );
    }

    /// 折算口径与内核 estimate_text_tokens 同一份：TUI 不依赖内核，两边各写一份，
    /// 这条盯着两边估出的 token 数一致
    #[test]
    fn token_count_follows_the_core_estimator() {
        for text in [
            "hello world, this is a longer ascii sample",
            "中文一字一个 token",
            "混合 mixed 文本 with 123 numbers",
            "emoji 😀也算宽字符",
        ] {
            let start = Instant::now();
            let mut rate = StreamRate::default();
            rate.record(text, start);
            let (tokens, _) = rate.window(start).expect("刚记的样本在窗口里");
            assert_eq!(
                tokens,
                wem_agent_core::agent::estimate::estimate_text_tokens(text),
                "{text:?}"
            );
        }
    }

    /// 长时间流不会把样本攒成无界的表：滑出窗口的样本在记新样本时就被剪掉
    #[test]
    fn a_long_stream_keeps_only_the_samples_inside_the_window() {
        let start = Instant::now();
        let mut rate = StreamRate::default();
        // 5 毫秒一片、连记 10 秒：窗口 3 秒，窗口内最多 601 条
        for i in 0..2000u64 {
            rate.record("字", start + Duration::from_millis(i * 5));
        }
        assert!(
            rate.samples.len() <= 601,
            "只留窗口内的样本，实际 {} 条",
            rate.samples.len()
        );
        assert_eq!(
            rate.tokens_per_second(start + Duration::from_secs(10)),
            Some(200),
            "窗口内 600 个字摊在 3 秒上"
        );
    }
}
