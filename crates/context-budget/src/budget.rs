//! 上下文预算配置与小窗口感知可用输入预算计算。

use agent_core::CoreError;
use serde::{Deserialize, Serialize};

use crate::window::DEFAULT_CONTEXT_WINDOW_TOKENS;

/// 默认模型输出预留 tokens。
pub const DEFAULT_OUTPUT_RESERVE_TOKENS: u64 = 4_096;
/// 默认安全余量 tokens（吸收估算误差与协议封装波动）。
pub const DEFAULT_SAFETY_MARGIN_TOKENS: u64 = 1_024;
/// 默认最大预留比例上限（百分比，防止小窗口被预留吃光）。
pub const DEFAULT_MAX_RESERVE_PERCENT: u8 = 25;
/// 允许配置的最大预留比例钳位上限（百分比）。
pub const MAX_ALLOWED_RESERVE_PERCENT: u8 = 90;

/// 上下文预算插件配置。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContextBudgetConfig {
    /// 未显式传入 `ContextInput.max_context_tokens` 时采用的默认总窗口。
    pub default_context_window: u64,
    /// 为模型输出预留的 tokens。
    pub output_reserve_tokens: u64,
    /// 额外安全余量 tokens。
    pub safety_margin_tokens: u64,
    /// 预留占总窗口的最高百分比上限（超过 `90` 自动钳位至 `90`）。
    pub max_reserve_percent: u8,
}

impl Default for ContextBudgetConfig {
    fn default() -> Self {
        Self {
            default_context_window: DEFAULT_CONTEXT_WINDOW_TOKENS,
            output_reserve_tokens: DEFAULT_OUTPUT_RESERVE_TOKENS,
            safety_margin_tokens: DEFAULT_SAFETY_MARGIN_TOKENS,
            max_reserve_percent: DEFAULT_MAX_RESERVE_PERCENT,
        }
    }
}

/// 计算在 `max_reserve_percent` 与至少保留 1 个输入 Token 约束下的总预留封顶值。
fn reserve_cap(context_window: u64, config: &ContextBudgetConfig) -> u64 {
    let cap_percent = u128::from(config.max_reserve_percent.min(MAX_ALLOWED_RESERVE_PERCENT));
    let cap_u128 = (u128::from(context_window) * cap_percent) / 100;
    let cap = u64::try_from(cap_u128).unwrap_or(u64::MAX);
    cap.min(context_window.saturating_sub(1))
}

/// 根据模型总上下文窗口与预留配置，计算可用于输入的有效预算（tokens）。
///
/// 扣减额受 `window * min(max_reserve_percent, 90) / 100` 封顶且至少为输入保留 1 token，
/// 避免小窗口配置下预留额直接把有效预算清零。
pub fn compute_input_budget(
    context_window: u64,
    config: &ContextBudgetConfig,
) -> Result<u64, CoreError> {
    if context_window == 0 {
        return Err(CoreError::InvalidInput {
            message: "上下文窗口大小必须大于 0".into(),
        });
    }

    let cap = reserve_cap(context_window, config);
    let desired = config
        .output_reserve_tokens
        .saturating_add(config.safety_margin_tokens);
    let effective_reserve = desired.min(cap);

    Ok(context_window - effective_reserve)
}

/// 根据模型总上下文窗口与预留配置，计算实际可分配给模型输出的最大 Token 数（结果至少为 1）。
///
/// 与 [`compute_input_budget`] 共用同一封顶算法：扣除安全余量后受总预留封顶限制，
/// 保证在窗口充足时满足 `输入预算 + effective_output_tokens + safety_margin ≤ context_window`。
#[must_use]
pub fn effective_output_tokens(context_window: u64, config: &ContextBudgetConfig) -> u64 {
    let cap = reserve_cap(context_window, config);
    let max_output = cap.saturating_sub(config.safety_margin_tokens);
    config.output_reserve_tokens.min(max_output).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_and_small_window_budget_formula() {
        let cfg = ContextBudgetConfig::default();
        assert_eq!(
            compute_input_budget(200_000, &cfg).expect("200k 合法"),
            194_880
        );
        assert_eq!(
            compute_input_budget(32_768, &cfg).expect("32k 合法"),
            27_648
        );
        assert_eq!(compute_input_budget(500, &cfg).expect("500 合法"), 375);
        assert_eq!(compute_input_budget(200, &cfg).expect("200 合法"), 150);
        assert_eq!(compute_input_budget(1, &cfg).expect("1 合法"), 1);
    }

    #[test]
    fn zero_window_returns_invalid_input() {
        let cfg = ContextBudgetConfig::default();
        let err = compute_input_budget(0, &cfg).expect_err("0 窗口必须报 InvalidInput");
        assert!(matches!(err, CoreError::InvalidInput { .. }));
    }

    #[test]
    fn clamps_reserve_percent_at_90_and_never_overflows_u64_max() {
        let cfg = ContextBudgetConfig {
            default_context_window: 1000,
            output_reserve_tokens: u64::MAX,
            safety_margin_tokens: u64::MAX,
            max_reserve_percent: 100,
        };
        assert_eq!(compute_input_budget(1000, &cfg).expect("1000 合法"), 100);
        let max_budget = compute_input_budget(u64::MAX, &cfg).expect("u64::MAX 无溢出");
        assert!(max_budget >= 1);
    }

    #[test]
    fn effective_output_tokens_shares_reserve_cap_and_holds_window_invariant() {
        let high_cfg = ContextBudgetConfig {
            output_reserve_tokens: 32_000,
            ..ContextBudgetConfig::default()
        };
        assert_eq!(effective_output_tokens(200_000, &high_cfg), 32_000);
        assert_eq!(
            compute_input_budget(200_000, &high_cfg).expect("200k 合法")
                + 32_000
                + high_cfg.safety_margin_tokens,
            200_000
        );

        let xhigh_cfg = ContextBudgetConfig {
            output_reserve_tokens: 64_000,
            ..ContextBudgetConfig::default()
        };
        let eff_xhigh = effective_output_tokens(200_000, &xhigh_cfg);
        assert_eq!(eff_xhigh, 48_976);
        let eff_xhigh_cfg = ContextBudgetConfig {
            output_reserve_tokens: eff_xhigh,
            ..ContextBudgetConfig::default()
        };
        assert_eq!(
            compute_input_budget(200_000, &eff_xhigh_cfg).expect("200k 合法")
                + eff_xhigh
                + eff_xhigh_cfg.safety_margin_tokens,
            200_000
        );

        let custom_cfg = ContextBudgetConfig {
            output_reserve_tokens: 8_192,
            ..ContextBudgetConfig::default()
        };
        assert_eq!(effective_output_tokens(200_000, &custom_cfg), 8_192);

        // 极小窗口与 0 窗口至少返回 1，不发生下溢或 panic。
        assert_eq!(effective_output_tokens(2_000, &high_cfg), 1);
        assert_eq!(effective_output_tokens(1, &high_cfg), 1);
        assert_eq!(effective_output_tokens(0, &high_cfg), 1);

        // max_reserve_percent 超过 90 钳位且 u64::MAX 无溢出。
        let clamped_cfg = ContextBudgetConfig {
            default_context_window: 10_000,
            output_reserve_tokens: 9_500,
            safety_margin_tokens: 500,
            max_reserve_percent: 100,
        };
        assert_eq!(effective_output_tokens(10_000, &clamped_cfg), 8_500);
        assert!(effective_output_tokens(u64::MAX, &clamped_cfg) >= 1);
    }
}
