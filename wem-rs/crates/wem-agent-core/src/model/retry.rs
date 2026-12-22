//! 通用重试策略：调用方通过 Retryable trait 声明哪些错误可重试。

use std::time::Duration;

use tokio::time::sleep;

// ─── 重试策略配置 ──────────────────────────────────────────────

#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// 最大重试次数（不含首次调用）
    pub max_retries: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            // 过载通常持续几十秒：3 次约 7 秒扛不住，会冒成用户可见的失败。
            // 5 次最坏约 31 秒（1+2+4+8+16），仍在一次可接受的等待内；
            // 服务端给了 Retry-After 就以建议为准（钳到 max_delay）
            max_retries: 5,
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(30),
        }
    }
}

impl RetryPolicy {
    fn delay_for_attempt(&self, attempt: u32) -> Duration {
        let exp_ms = self.base_delay.as_millis() as u64 * 2u64.pow(attempt);
        let capped = exp_ms.min(self.max_delay.as_millis() as u64);
        Duration::from_millis(capped)
    }
}

// ─── Retryable trait ──────────────────────────────────────────

pub trait Retryable {
    fn is_retryable(&self) -> bool;

    /// 服务端建议的等待时长（如 429 的 retry-after）；无建议时 None
    fn retry_after(&self) -> Option<Duration> {
        None
    }
}

// ─── 重试执行 ────────────────────────────────────────────────

/// 带重试的异步操作。首次执行失败后按指数退避重试，直到成功或达到最大重试次数。
/// 等待时长：服务端有 retry_after 建议则采用（钳到上限），否则指数退避；
/// 两者都加 ±20% 抖动——防多会话同时重试的尖峰。
pub async fn retry<F, Fut, T, E>(policy: &RetryPolicy, f: F) -> Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, E>>,
    E: Retryable + std::fmt::Debug,
{
    retry_with(policy, |_, _, _, _| {}, f).await
}

/// 同 retry，但每次决定重试时先把这件事告诉 on_retry，再开始等。
/// on_retry 拿到：第几次重试（从 1 起）、重试上限、这次实际要等的时长（已含
/// Retry-After 与抖动）、刚失败的那个错误。最坏一次重试要沉默半分钟，界面全靠
/// 这四样说明「不是卡死」；时长必须是抖动之后的实际值，界面说的倒计时才是真的。
/// 契约：只在确定还要再试一次时才调用它——错误可重试且次数还没用完，因此拿到的
/// 错误一定 is_retryable()，最后一次失败不会报一条没人等的等待。
/// 观察者是同步的，错误按值交出：带引用参数的闭包签名里有一个高阶生命周期，
/// 整段重试就证明不了 Send，进不了 tokio::spawn。重试的决定在这之前已经做完，
/// 错误留着的唯一用途就是告诉观察者
pub async fn retry_with<F, Fut, O, T, E>(
    policy: &RetryPolicy,
    mut on_retry: O,
    mut f: F,
) -> Result<T, E>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, E>>,
    E: Retryable + std::fmt::Debug,
    O: FnMut(u32, u32, Duration, E),
{
    for attempt in 0..=policy.max_retries {
        match f().await {
            Ok(v) => return Ok(v),
            Err(e) => {
                if !e.is_retryable() || attempt == policy.max_retries {
                    return Err(e);
                }
                tracing::warn!(attempt, error = ?e, "Retryable error, backing off...");
                let wait = jitter(
                    e.retry_after()
                        .map(|d| d.min(policy.max_delay))
                        .unwrap_or_else(|| policy.delay_for_attempt(attempt)),
                );
                on_retry(attempt + 1, policy.max_retries, wait, e);
                sleep(wait).await;
            }
        }
    }
    // 循环体在最后一次尝试时必然返回；编译器看不出这一点
    unreachable!("retry loop must exhaust all attempts and return")
}

/// ±20% 抖动（种子取纳秒时钟低位——无需引入随机数依赖）
fn jitter(d: Duration) -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let pct = 80 + (nanos % 41) as u64; // 80..=120
    d * pct as u32 / 100
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jitter_within_bounds() {
        let base = Duration::from_millis(1000);
        for _ in 0..50 {
            let j = jitter(base);
            assert!(j >= Duration::from_millis(800), "过小: {j:?}");
            assert!(j <= Duration::from_millis(1200), "过大: {j:?}");
        }
    }

    /// 退避序列翻倍、到上限封顶：1、2、4、8、16、30（第六次钳到上限）。
    /// 这条序列就是过载时用户要等的时长，改它等于改等待体验
    #[test]
    fn backoff_doubles_and_caps() {
        let policy = RetryPolicy::default();
        let secs = |attempt: u32| policy.delay_for_attempt(attempt).as_secs();
        assert_eq!(
            [secs(0), secs(1), secs(2), secs(3), secs(4), secs(5)],
            [1, 2, 4, 8, 16, 30]
        );
        assert_eq!(policy.max_retries, 5, "五次重试最坏约 31 秒");
    }

    /// 脚本化失败：前 fail_times 次返回同一个错误，之后成功
    #[derive(Debug)]
    struct ScriptedFailure {
        retryable: bool,
        retry_after: Option<Duration>,
    }

    impl Retryable for ScriptedFailure {
        fn is_retryable(&self) -> bool {
            self.retryable
        }

        fn retry_after(&self) -> Option<Duration> {
            self.retry_after
        }
    }

    /// 一次重试通知：第几次重试（从 1 起）、重试上限、这次实际要等的时长
    type Notice = (u32, u32, Duration);

    async fn run_scripted(
        fail_times: u32,
        failure: ScriptedFailure,
    ) -> (u32, Duration, Vec<Notice>) {
        let policy = RetryPolicy::default();
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let notices = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let started = tokio::time::Instant::now();
        let result = retry_with(
            &policy,
            {
                let notices = notices.clone();
                move |attempt, max_attempts, delay, error: ScriptedFailure| {
                    assert!(error.retryable, "通知拿到的是刚失败的那个错误");
                    notices.lock().unwrap_or_else(|e| e.into_inner()).push((
                        attempt,
                        max_attempts,
                        delay,
                    ));
                }
            },
            {
                let attempts = attempts.clone();
                move || {
                    attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    let attempts_now = attempts.load(std::sync::atomic::Ordering::SeqCst);
                    let failure = ScriptedFailure {
                        retryable: failure.retryable,
                        retry_after: failure.retry_after,
                    };
                    async move {
                        if attempts_now <= fail_times {
                            Err(failure)
                        } else {
                            Ok(())
                        }
                    }
                }
            },
        )
        .await;
        assert!(result.is_ok(), "脚本最后必然成功");
        (
            attempts.load(std::sync::atomic::Ordering::SeqCst),
            started.elapsed(),
            notices.lock().unwrap_or_else(|e| e.into_inner()).clone(),
        )
    }

    /// 服务端说「等 30 秒」就等它说的（钳到上限、±20% 抖动），而不是按自己的
    /// 指数退避猜——429 的重发时机由服务端定
    #[tokio::test(start_paused = true)]
    async fn retry_after_from_the_server_wins_over_local_backoff() {
        let (attempts, elapsed, notices) = run_scripted(
            1,
            ScriptedFailure {
                retryable: true,
                retry_after: Some(Duration::from_secs(30)),
            },
        )
        .await;
        assert_eq!(attempts, 2, "一次失败后重试一次");
        assert!(
            elapsed >= Duration::from_millis(24_000) && elapsed <= Duration::from_millis(36_000),
            "等待应贴着服务端建议的 30s（±20% 抖动），实际 {elapsed:?}"
        );
        let [(_, _, reported)] = notices.as_slice() else {
            panic!("一次重试恰好一条通知: {notices:?}")
        };
        assert!(
            *reported >= Duration::from_millis(24_000)
                && *reported <= Duration::from_millis(36_000),
            "报出去的等待就是实际睡的那段（服务端建议加抖动），实际报了 {reported:?}"
        );
    }

    /// 每次重试都先报出去再等：连败三次 → 三条通知，序号 1、2、3，上限 5，等待
    /// 一档翻一倍（1s、2s、4s，各带 ±20% 抖动）；三次睡眠加起来就是报出去的
    /// 三段等待——报少了，界面的倒计时会比实际先归零
    #[tokio::test(start_paused = true)]
    async fn every_retry_is_reported_with_its_number_and_the_delay_actually_waited() {
        let (attempts, elapsed, notices) = run_scripted(
            3,
            ScriptedFailure {
                retryable: true,
                retry_after: None,
            },
        )
        .await;
        assert_eq!(attempts, 4, "首发加三次重试");
        assert_eq!(
            notices
                .iter()
                .map(|(attempt, max_attempts, _)| (*attempt, *max_attempts))
                .collect::<Vec<_>>(),
            vec![(1, 5), (2, 5), (3, 5)],
            "第几次重试从 1 数起，上限是策略的五次"
        );
        // 退避一档翻一倍：1s、2s、4s
        let mut backoff = Duration::from_secs(1);
        for (_, _, delay) in &notices {
            assert!(
                *delay >= backoff * 4 / 5 && *delay <= backoff * 6 / 5,
                "等待应是 {backoff:?} 退避加 ±20% 抖动，实际报了 {delay:?}"
            );
            backoff *= 2;
        }
        let waited: Duration = notices.iter().map(|(_, _, delay)| *delay).sum();
        // 报出去的不能比实际睡的短：短了，界面的倒计时会先归零。暂停时钟的定时器
        // 按毫秒向上对齐，三次睡眠合计只会多出几毫秒
        assert!(
            elapsed >= waited && elapsed <= waited + Duration::from_millis(10),
            "三次睡眠加起来就是报出去的三段等待：等了 {elapsed:?}，报了 {waited:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn non_retryable_failures_are_attempted_once() {
        let policy = RetryPolicy::default();
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let result: Result<(), ScriptedFailure> = retry(&policy, {
            let attempts = attempts.clone();
            move || {
                attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                async move {
                    Err(ScriptedFailure {
                        retryable: false,
                        retry_after: None,
                    })
                }
            }
        })
        .await;
        assert!(result.is_err());
        assert_eq!(
            attempts.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "不可重试的错误只尝试一次"
        );
    }
}
