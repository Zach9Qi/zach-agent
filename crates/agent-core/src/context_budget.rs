//! 上下文默认窗口常量、预算配置与小窗口感知可用输入预算公式（ADR-0025、ADR-0027）。
//!
//! 零外部运行时依赖，下沉至 `agent-core` 以便无头运行时与各类上下文插件共享单一真相源。

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// 未命中内置精确目录时的默认上下文窗口大小（tokens）。
pub const DEFAULT_CONTEXT_WINDOW_TOKENS: u64 = 200_000;
/// 默认模型输出预留 tokens。
pub const DEFAULT_OUTPUT_RESERVE_TOKENS: u64 = 4_096;
/// 默认安全余量 tokens（吸收估算误差与协议封装波动）。
pub const DEFAULT_SAFETY_MARGIN_TOKENS: u64 = 1_024;
/// 默认最大预留比例上限（百分比，防止小窗口被预留吃光）。
pub const DEFAULT_MAX_RESERVE_PERCENT: u8 = 25;
/// 允许配置的最大预留比例钳位上限（百分比）。
pub const MAX_ALLOWED_RESERVE_PERCENT: u8 = 90;
/// 默认自动压缩触发阈值百分比（85%）。
pub const DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT: u8 = 85;
/// 自动压缩触发阈值允许下限（百分比，50%）。
pub const MIN_AUTO_COMPACT_THRESHOLD_PERCENT: u8 = 50;
/// 自动压缩触发阈值允许上限（百分比，85%，遵循“仅可提前”原则）。
pub const MAX_AUTO_COMPACT_THRESHOLD_PERCENT: u8 = 85;

/// 上下文预算配置。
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

/// 单一字符计数到 Token 数的确定性估算公式（ASCII 每 4 字符向上取整计 1 token，非 ASCII 每字符计 2 tokens）。
#[must_use]
pub const fn tokens_from_char_counts(ascii_chars: u64, non_ascii_chars: u64) -> u64 {
    ascii_chars
        .div_ceil(4)
        .saturating_add(non_ascii_chars.saturating_mul(2))
}

/// 估算纯文本的确定性 Token 数（供上下文管理与内置工具预算上限单源共用）。
#[must_use]
pub fn estimate_text_tokens(text: &str) -> u64 {
    let mut ascii_chars: u64 = 0;
    let mut non_ascii_chars: u64 = 0;
    for ch in text.chars() {
        if ch.is_ascii() {
            ascii_chars = ascii_chars.saturating_add(1);
        } else {
            non_ascii_chars = non_ascii_chars.saturating_add(1);
        }
    }
    tokens_from_char_counts(ascii_chars, non_ascii_chars)
}
