//! 上下文预算公式与模型窗口解析表测试（原 `context-budget` 重导出测试迁移至此，见 ADR-0025 第 1 节）。

use agent_core::{
    ContextBudgetConfig, CoreError, DEFAULT_CONTEXT_WINDOW_TOKENS, ProtocolKind,
    compute_input_budget, effective_output_tokens, resolve_effective_context_window,
    resolve_model_context_window,
};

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

#[test]
fn resolves_anthropic_models_and_prefixes() {
    assert_eq!(
        resolve_model_context_window(ProtocolKind::AnthropicMessages, "claude-sonnet-4-5"),
        200_000
    );
    assert_eq!(
        resolve_model_context_window(
            ProtocolKind::AnthropicMessages,
            "  Anthropic/Claude-3-5-Sonnet-20241022  "
        ),
        200_000
    );
    assert_eq!(
        resolve_model_context_window(
            ProtocolKind::AnthropicMessages,
            "openrouter/anthropic/claude-3-5-sonnet:beta"
        ),
        200_000
    );
    assert_eq!(
        resolve_model_context_window(
            ProtocolKind::AnthropicMessages,
            "anthropic.claude-3-5-sonnet-20241022-v2:0"
        ),
        200_000
    );
    assert_eq!(
        resolve_model_context_window(
            ProtocolKind::AnthropicMessages,
            "us.anthropic.claude-opus-4-20250514-v1:0"
        ),
        200_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::AnthropicMessages, "claude-2.1"),
        200_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::AnthropicMessages, "claude-2.0"),
        100_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::AnthropicMessages, "claude-2.0-20231121"),
        100_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::AnthropicMessages, "claude-2"),
        100_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::AnthropicMessages, "claude-2-latest"),
        100_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::AnthropicMessages, "claude-2@20230711"),
        100_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::AnthropicMessages, "claude-instant-1.2"),
        100_000
    );
}

#[test]
fn resolves_openai_models_by_specificity() {
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "gpt-4.1-2025-04-14"),
        1_000_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "openai/gpt-4.1-mini"),
        1_000_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "openai.gpt-4o"),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "us.openai.gpt-4o"),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "gpt-5-chat-latest"),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "gpt-5-2025-08-07"),
        400_000
    );
    assert_eq!(
        resolve_model_context_window(
            ProtocolKind::OpenAiChatCompletions,
            "gpt-4o-mini-2024-07-18"
        ),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "chatgpt-4o-latest"),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(
            ProtocolKind::OpenAiChatCompletions,
            "gpt-4-turbo-2024-04-09"
        ),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-4-32k-0613"),
        32_768
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-4"),
        8_192
    );
    // 精确匹配 `gpt-4` 携带各类标签与日期/通道后缀：必须先规范化剥离后缀才能命中 8_192。
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-4-latest"),
        8_192
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-4-2024-01-01"),
        8_192
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-4-20240101"),
        8_192
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-4:free"),
        8_192
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-4@20240101"),
        8_192
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "openai.gpt-4:free"),
        8_192
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-4-0613"),
        8_192
    );
    // 反例：4 位数字后缀不应按 8 位日期误剥离。
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-4-9999"),
        DEFAULT_CONTEXT_WINDOW_TOKENS
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-3.5-turbo"),
        16_384
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "o1-mini-2024-09-12"),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "o1-preview"),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "o1"),
        200_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "o1-2024-12-17"),
        200_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "o3-mini"),
        200_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "o3@20250131"),
        200_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiResponses, "o4-mini@20250416"),
        200_000
    );
}

#[test]
fn resolves_third_party_models_and_unknown_fallback() {
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "google/gemini-2.5-pro"),
        1_000_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "qwen-long"),
        1_000_000
    );
    assert_eq!(
        resolve_model_context_window(
            ProtocolKind::OpenAiChatCompletions,
            "deepseek/deepseek-r1:free"
        ),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "qwen3-235b-a22b"),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "qwen-max-latest"),
        32_768
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "glm-4-plus"),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "kimi-k2-0711-preview"),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "moonshot-v1-8k"),
        8_192
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "moonshot-v1-32k"),
        32_768
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "moonshot-v1-128k"),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(
            ProtocolKind::OpenAiChatCompletions,
            "meta-llama/llama-3.3-70b"
        ),
        128_000
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::OpenAiChatCompletions, "llama-3-8b-instruct"),
        8_192
    );
    assert_eq!(
        resolve_model_context_window(
            ProtocolKind::OpenAiChatCompletions,
            "my-private-finetune-v1"
        ),
        DEFAULT_CONTEXT_WINDOW_TOKENS
    );
    assert_eq!(
        resolve_model_context_window(ProtocolKind::AnthropicMessages, "   "),
        DEFAULT_CONTEXT_WINDOW_TOKENS
    );
    assert_eq!(
        resolve_effective_context_window(ProtocolKind::AnthropicMessages, "gpt-4", Some(64_000)),
        64_000
    );
    assert_eq!(
        resolve_effective_context_window(ProtocolKind::OpenAiChatCompletions, "gpt-4", None),
        8_192
    );
}
