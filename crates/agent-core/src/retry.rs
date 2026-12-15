//! 单层重试策略 `RetryPolicy`、指数退避抖动与 60s 封顶快败决策（ADR-0034 第 3 节）。

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::{CoreError, ProviderRecoveryAction};

/// 主对话单步默认最大重试次数（共 5 次尝试）。
pub const DEFAULT_RETRY_MAX_RETRIES: u32 = 4;

/// 主对话指数退避起步基数（毫秒）。
pub const DEFAULT_RETRY_BASE_DELAY_MS: u64 = 1_000;

/// 主对话单次重试等待硬封顶（60 秒）；上游 `retry_after_ms` 超过该值直接快速失败。
pub const DEFAULT_RETRY_MAX_WAIT_MS: u64 = 60_000;

/// 默认抖动比例（`±25%`）。
pub const DEFAULT_RETRY_JITTER_PERCENT: u8 = 25;

/// 上下文摘要路径默认最大重试次数（共 3 次尝试）。
pub const SUMMARY_RETRY_MAX_RETRIES: u32 = 2;

/// 上下文摘要路径指数退避起步基数（毫秒）。
pub const SUMMARY_RETRY_BASE_DELAY_MS: u64 = 1_000;

/// 上下文摘要路径单次重试等待硬封顶（15 秒）。
pub const SUMMARY_RETRY_MAX_WAIT_MS: u64 = 15_000;

/// 单层重试策略配置（主步循环与摘要路径共享同一决策模型，禁止模型自动降级）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RetryPolicy {
    pub max_retries: u32,
    pub base_delay_ms: u64,
    pub max_wait_ms: u64,
    /// 指数退避抖动幅度百分比（`0..=50`；为 `0` 时返回确定性退避时长）。
    pub jitter_percent: u8,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: DEFAULT_RETRY_MAX_RETRIES,
            base_delay_ms: DEFAULT_RETRY_BASE_DELAY_MS,
            max_wait_ms: DEFAULT_RETRY_MAX_WAIT_MS,
            jitter_percent: DEFAULT_RETRY_JITTER_PERCENT,
        }
    }
}

impl RetryPolicy {
    /// 上下文摘要路径使用的轻量重试策略（最多 2 次重试、单次等待封顶 15s）。
    #[must_use]
    pub const fn summary_default() -> Self {
        Self {
            max_retries: SUMMARY_RETRY_MAX_RETRIES,
            base_delay_ms: SUMMARY_RETRY_BASE_DELAY_MS,
            max_wait_ms: SUMMARY_RETRY_MAX_WAIT_MS,
            jitter_percent: DEFAULT_RETRY_JITTER_PERCENT,
        }
    }

    /// 禁用自动重试（仅 1 次尝试，供无需重试的定向单测使用）。
    #[must_use]
    pub const fn no_retry() -> Self {
        Self {
            max_retries: 0,
            base_delay_ms: 0,
            max_wait_ms: 0,
            jitter_percent: 0,
        }
    }

    /// 本策略允许的最大尝试总次数（首次调用 + `max_retries` 次重试）。
    #[must_use]
    pub const fn max_attempts(&self) -> u32 {
        self.max_retries.saturating_add(1)
    }

    /// 依据上游错误与已消耗重试次数裁决是否继续重试及退避时长。
    #[must_use]
    pub fn decide(&self, err: &CoreError, retries_used: u32) -> RetryDecision {
        let CoreError::Provider {
            code,
            message,
            recovery,
            retry_after_ms,
            status_code,
        } = err
        else {
            return RetryDecision::Abort(err.clone());
        };

        if !recovery.is_retryable() {
            return RetryDecision::Abort(err.clone());
        }

        if let Some(wait_ms) = *retry_after_ms
            && wait_ms > self.max_wait_ms
        {
            let wait_hint = format_wait_duration(wait_ms);
            let limit_hint = format_wait_duration(self.max_wait_ms);
            let annotated = CoreError::Provider {
                code: code.clone(),
                message: format!(
                    "{message}（上游要求等待 {wait_hint}，超过自动重试上限 {limit_hint}，已快速失败）"
                ),
                recovery: *recovery,
                retry_after_ms: Some(wait_ms),
                status_code: *status_code,
            };
            return RetryDecision::Abort(annotated);
        }

        if retries_used >= self.max_retries {
            return RetryDecision::Abort(err.clone());
        }

        let delay_ms = retry_after_ms
            .unwrap_or_else(|| self.compute_backoff_ms(retries_used))
            .min(self.max_wait_ms);
        RetryDecision::Retry {
            delay_ms,
            recovery: *recovery,
            reason: retry_reason(*recovery, code.as_deref()),
        }
    }

    /// 计算第 `retry_index` 次（0-based）重试的指数退避毫秒数（含抖动并封顶 `max_wait_ms`）。
    #[must_use]
    pub fn compute_backoff_ms(&self, retry_index: u32) -> u64 {
        let multiplier = 1u64.checked_shl(retry_index.min(16)).unwrap_or(u64::MAX);
        let capped_base = self
            .base_delay_ms
            .saturating_mul(multiplier)
            .min(self.max_wait_ms);
        if capped_base == 0 || self.jitter_percent == 0 {
            return capped_base;
        }
        let clamped_pct = u64::from(self.jitter_percent.min(50));
        let span = capped_base.saturating_mul(clamped_pct) / 100;
        if span == 0 {
            return capped_base;
        }
        let width = span.saturating_mul(2).saturating_add(1);
        let offset = next_jitter_u64() % width;
        capped_base
            .saturating_sub(span)
            .saturating_add(offset)
            .min(self.max_wait_ms)
    }
}

/// `RetryPolicy::decide` 的结构化裁决结果。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RetryDecision {
    Retry {
        delay_ms: u64,
        recovery: ProviderRecoveryAction,
        reason: String,
    },
    Abort(CoreError),
}

fn retry_reason(recovery: ProviderRecoveryAction, code: Option<&str>) -> String {
    match recovery {
        ProviderRecoveryAction::RateLimitedOrOverloaded => "上游限流或服务过载".to_owned(),
        ProviderRecoveryAction::TransientTransport => match code {
            Some("stream_idle_timeout") => "响应流等待超时".to_owned(),
            Some("stream_disconnected") => "响应流意外中断".to_owned(),
            Some("connect_timeout") => "连接上游响应头超时".to_owned(),
            _ => "上游临时传输故障".to_owned(),
        },
        ProviderRecoveryAction::ContextOverflow => "上下文窗口超限".to_owned(),
        ProviderRecoveryAction::Fatal => "不可恢复错误".to_owned(),
    }
}

/// 将毫秒等待时长格式化为人类可读提示（精确保留亚秒信息）。
#[must_use]
pub fn format_wait_duration(wait_ms: u64) -> String {
    if wait_ms.is_multiple_of(1_000) {
        format!("{} 秒", wait_ms / 1_000)
    } else {
        format!(
            "{}.{} 秒（{} ms）",
            wait_ms / 1_000,
            (wait_ms % 1_000) / 100,
            wait_ms
        )
    }
}

fn next_jitter_u64() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| {
        u64::try_from(d.as_nanos() & u128::from(u64::MAX)).unwrap_or(0)
    });
    let seq = COUNTER.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed);
    let mut z = seq.wrapping_add(nanos);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::{RetryPolicy, format_wait_duration};

    #[test]
    fn compute_backoff_ms_follows_exponential_growth_caps_and_jitter_bounds() {
        // 1. jitter_percent = 0 时严格按 2^retry_index 倍增并封顶 max_wait_ms
        let deterministic = RetryPolicy {
            jitter_percent: 0,
            ..RetryPolicy::default()
        };
        let seq: Vec<u64> = (0..=8)
            .map(|idx| deterministic.compute_backoff_ms(idx))
            .collect();
        assert_eq!(
            seq,
            vec![
                1_000, 2_000, 4_000, 8_000, 16_000, 32_000, 60_000, 60_000, 60_000
            ]
        );
        assert_eq!(deterministic.compute_backoff_ms(100), 60_000);

        // 2. 摘要默认策略最多 2 次重试（3 次尝试）、确定性退避封顶 15_000 ms
        let summary_det = RetryPolicy {
            jitter_percent: 0,
            ..RetryPolicy::summary_default()
        };
        assert_eq!(summary_det.max_retries, 2);
        assert_eq!(summary_det.max_attempts(), 3);
        assert_eq!(summary_det.compute_backoff_ms(0), 1_000);
        assert_eq!(summary_det.compute_backoff_ms(1), 2_000);
        assert_eq!(summary_det.compute_backoff_ms(4), 15_000);

        // 3. no_retry / base_delay_ms = 0 恒返回 0
        assert_eq!(RetryPolicy::no_retry().compute_backoff_ms(0), 0);
        assert_eq!(RetryPolicy::no_retry().compute_backoff_ms(3), 0);

        // 4. 默认 ±25% 抖动严格落在理论区间内且绝不突破 max_wait_ms 封顶
        let jittered = RetryPolicy::default();
        for (retry_idx, min_ms, max_ms) in [
            (0u32, 750u64, 1_250u64),
            (1, 1_500, 2_500),
            (2, 3_000, 5_000),
            (3, 6_000, 10_000),
            (6, 45_000, 60_000),
        ] {
            for _ in 0..32 {
                let d = jittered.compute_backoff_ms(retry_idx);
                assert!(
                    (min_ms..=max_ms).contains(&d),
                    "retry_index={retry_idx} 退避 {d}ms 超出预期区间 [{min_ms}, {max_ms}]"
                );
            }
        }
    }

    #[test]
    fn format_wait_duration_handles_whole_and_sub_second_values() {
        assert_eq!(format_wait_duration(0), "0 秒");
        assert_eq!(format_wait_duration(1_000), "1 秒");
        assert_eq!(format_wait_duration(60_000), "60 秒");
        assert_eq!(format_wait_duration(90_000), "90 秒");
        assert_eq!(format_wait_duration(500), "0.5 秒（500 ms）");
        assert_eq!(format_wait_duration(60_001), "60.0 秒（60001 ms）");
        assert_eq!(format_wait_duration(60_500), "60.5 秒（60500 ms）");
        assert_eq!(format_wait_duration(61_250), "61.2 秒（61250 ms）");
    }
}
