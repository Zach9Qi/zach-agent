//! 四层上下文管理配置常量与共享预算覆盖辅助。

pub use agent_core::{
    ContextBudgetConfig, DEFAULT_AUTO_COMPACT_THRESHOLD_PERCENT, DEFAULT_CONTEXT_WINDOW_TOKENS,
    DEFAULT_MAX_RESERVE_PERCENT, DEFAULT_OUTPUT_RESERVE_TOKENS, DEFAULT_SAFETY_MARGIN_TOKENS,
    MAX_ALLOWED_RESERVE_PERCENT, MAX_AUTO_COMPACT_THRESHOLD_PERCENT,
    MIN_AUTO_COMPACT_THRESHOLD_PERCENT,
};

/// 触发自动压缩阈值公式的默认安全缓冲（tokens），大窗口下配合阈值百分比共同封顶。
pub const DEFAULT_COMPACT_BUFFER_TOKENS: u64 = 16_384;
/// 第 2 层摘要切分时默认保留在上下文尾部的原文 Token 上限（与 `window * 15%` 取较小值）。
pub const DEFAULT_KEEP_RECENT_TOKENS: u64 = 20_000;
/// 第 1 层单个 `ToolResult` 文本块的默认字节软上限（32 KiB）。
pub const DEFAULT_MICRO_PRUNE_SOFT_CAP_BYTES: usize = 32 * 1024;
/// 第 1 层单个 `ToolResult` 文本块的默认 Token 软上限（同时受 `input_budget / 3` 封顶）。
pub const DEFAULT_MICRO_PRUNE_SOFT_CAP_TOKENS: u64 = 12_000;
/// 第 1 层头尾软保护保留的头部最大字节数。
pub const DEFAULT_MICRO_PRUNE_KEEP_HEAD_BYTES: usize = 2_048;
/// 第 1 层头尾软保护保留的尾部最大字节数。
pub const DEFAULT_MICRO_PRUNE_KEEP_TAIL_BYTES: usize = 2_048;
/// 第 2 层滚动增量摘要调用的输出上限（tokens，无推理）。
pub const SUMMARY_OUTPUT_MAX_TOKENS: u32 = 4_096;
/// 第 2 层 Forked 压缩复用主对话推理强度时的输出上限（tokens，给思考与摘要留足空间）。
pub const SUMMARY_OUTPUT_MAX_TOKENS_WITH_REASONING: u32 = 8_192;

/// 控制第 0～3 层管线行为的确定性配置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextManagerConfig {
    pub budget: ContextBudgetConfig,
    pub compact_buffer_tokens: u64,
    pub keep_recent_tokens: u64,
    pub micro_prune_enabled: bool,
    pub micro_prune_soft_cap_bytes: usize,
    pub micro_prune_soft_cap_tokens: u64,
    pub micro_prune_keep_head_bytes: usize,
    pub micro_prune_keep_tail_bytes: usize,
}

impl Default for ContextManagerConfig {
    fn default() -> Self {
        Self {
            budget: ContextBudgetConfig::default(),
            compact_buffer_tokens: DEFAULT_COMPACT_BUFFER_TOKENS,
            keep_recent_tokens: DEFAULT_KEEP_RECENT_TOKENS,
            micro_prune_enabled: true,
            micro_prune_soft_cap_bytes: DEFAULT_MICRO_PRUNE_SOFT_CAP_BYTES,
            micro_prune_soft_cap_tokens: DEFAULT_MICRO_PRUNE_SOFT_CAP_TOKENS,
            micro_prune_keep_head_bytes: DEFAULT_MICRO_PRUNE_KEEP_HEAD_BYTES,
            micro_prune_keep_tail_bytes: DEFAULT_MICRO_PRUNE_KEEP_TAIL_BYTES,
        }
    }
}

/// 将请求级 `max_output_tokens` 覆盖合并入基础预算配置，供准备阶段与摘要阶段共享。
pub(crate) fn effective_budget_config(
    base: &ContextBudgetConfig,
    max_output_tokens: Option<u64>,
) -> ContextBudgetConfig {
    match max_output_tokens {
        Some(tokens) => ContextBudgetConfig {
            output_reserve_tokens: tokens,
            ..base.clone()
        },
        None => base.clone(),
    }
}
