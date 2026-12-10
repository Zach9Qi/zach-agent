//! 上下文预算配置与公式重导出（唯一实现已下沉至 `agent_core::context_budget`，见 ADR-0025 第 1 节）。

#[cfg(test)]
use agent_core::CoreError;

pub use agent_core::{
    ContextBudgetConfig, DEFAULT_MAX_RESERVE_PERCENT, DEFAULT_OUTPUT_RESERVE_TOKENS,
    DEFAULT_SAFETY_MARGIN_TOKENS, MAX_ALLOWED_RESERVE_PERCENT, compute_input_budget,
    effective_output_tokens,
};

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
