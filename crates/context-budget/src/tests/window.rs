#![cfg(test)]

use super::*;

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
}
