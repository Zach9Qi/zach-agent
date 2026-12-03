//! 模型上下文窗口解析表（按规范化模型名匹配主流模型族，未知模型回落保守默认值）。

use agent_core::ProtocolKind;

/// 未知或自定义模型的保守默认上下文窗口大小（tokens）。
pub const DEFAULT_CONTEXT_WINDOW_TOKENS: u64 = 32_768;

/// 规范化模型标识：去空白转小写、取最后一个 `/` 非空段、剥离厂商与区域前缀、
/// 去除 `@`/`:` 标签，并循环剥离尾部 `-latest` / `-YYYY-MM-DD` / `-YYYYMMDD` 后缀。
fn normalize_model_id(raw: &str) -> String {
    let lower = raw.trim().to_ascii_lowercase();
    if lower.is_empty() {
        return String::new();
    }

    let segment = if lower.contains('/') {
        lower
            .rsplit('/')
            .find(|part| !part.is_empty())
            .unwrap_or("")
    } else {
        lower.as_str()
    };

    // 兼容 Bedrock 区域前缀（如 `us.anthropic.claude-...`）与厂商前缀（`anthropic.`/`openai.`）。
    let without_region = strip_region_vendor_prefix(segment);
    let without_vendor = without_region
        .strip_prefix("anthropic.")
        .or_else(|| without_region.strip_prefix("openai."))
        .unwrap_or(without_region);

    let stem = without_vendor
        .split(['@', ':'])
        .next()
        .unwrap_or(without_vendor);

    strip_trailing_channel_and_dates(stem).to_owned()
}

fn strip_region_vendor_prefix(name: &str) -> &str {
    for region in ["us.", "eu.", "ap.", "apac.", "global."] {
        if let Some(rest) = name.strip_prefix(region)
            && (rest.starts_with("anthropic.") || rest.starts_with("openai."))
        {
            return rest;
        }
    }
    name
}

fn strip_trailing_channel_and_dates(mut name: &str) -> &str {
    loop {
        if let Some(stripped) = name.strip_suffix("-latest") {
            name = stripped;
            continue;
        }
        if let Some(stripped) = strip_hyphen_yyyy_mm_dd(name) {
            name = stripped;
            continue;
        }
        if let Some(stripped) = strip_hyphen_yyyymmdd(name) {
            name = stripped;
            continue;
        }
        return name;
    }
}

fn strip_hyphen_yyyy_mm_dd(name: &str) -> Option<&str> {
    let bytes = name.as_bytes();
    if bytes.len() <= 11 {
        return None;
    }
    let start = bytes.len() - 11;
    let tail = &bytes[start..];
    let matches_pattern = tail[0] == b'-'
        && tail[1..5].iter().all(u8::is_ascii_digit)
        && tail[5] == b'-'
        && tail[6..8].iter().all(u8::is_ascii_digit)
        && tail[8] == b'-'
        && tail[9..11].iter().all(u8::is_ascii_digit);
    matches_pattern.then(|| &name[..start])
}

fn strip_hyphen_yyyymmdd(name: &str) -> Option<&str> {
    let bytes = name.as_bytes();
    if bytes.len() <= 9 {
        return None;
    }
    let start = bytes.len() - 9;
    let tail = &bytes[start..];
    let matches_pattern = tail[0] == b'-' && tail[1..9].iter().all(u8::is_ascii_digit);
    matches_pattern.then(|| &name[..start])
}

/// 按协议与模型标识解析模型总上下文窗口大小（tokens）。
///
/// 未知模型或空串回落至保守默认值 [`DEFAULT_CONTEXT_WINDOW_TOKENS`]。
#[must_use]
pub fn resolve_model_context_window(protocol: ProtocolKind, model: &str) -> u64 {
    // 网关与中转站允许任意协议承载跨厂商模型，因此优先按规范化模型族查表，
    // 协议参数保留给未来协议级覆盖而不强行按协议猜大窗口。
    let _ = protocol;
    let name = normalize_model_id(model);
    if name.is_empty() {
        return DEFAULT_CONTEXT_WINDOW_TOKENS;
    }

    // 1. Anthropic 系列（先具体后宽泛：`claude-2` / `2.0` / `instant` 100k，其余 `claude-*` 200k）
    if name == "claude-2"
        || name == "claude-2.0"
        || name.starts_with("claude-2.0-")
        || name.starts_with("claude-instant")
    {
        return 100_000;
    }
    if name.starts_with("claude-") {
        return 200_000;
    }

    // 2. OpenAI 系列（先具体版本后宽泛前缀）
    if name.starts_with("gpt-4.1") {
        return 1_000_000;
    }
    if name.starts_with("gpt-5-chat") {
        return 128_000;
    }
    if name.starts_with("gpt-5") {
        return 400_000;
    }
    if name.starts_with("gpt-4o")
        || name.starts_with("chatgpt-4o")
        || name.starts_with("gpt-4-turbo")
        || name.starts_with("gpt-4-1106")
        || name.starts_with("gpt-4-0125")
        || name.starts_with("gpt-4-vision")
        || name.starts_with("gpt-oss")
    {
        return 128_000;
    }
    if name.starts_with("gpt-4-32k") {
        return 32_768;
    }
    if name == "gpt-4" || name.starts_with("gpt-4-0314") || name.starts_with("gpt-4-0613") {
        return 8_192;
    }
    if name.starts_with("gpt-3.5") {
        return 16_384;
    }
    if name.starts_with("o1-preview") || name.starts_with("o1-mini") {
        return 128_000;
    }
    if name == "o1"
        || name.starts_with("o1-")
        || name == "o3"
        || name.starts_with("o3-")
        || name.starts_with("o4-mini")
        || name.starts_with("codex-mini")
    {
        return 200_000;
    }

    // 3. 第三方常见模型族
    if name.starts_with("gemini-1.5")
        || name.starts_with("gemini-2.0")
        || name.starts_with("gemini-2.5")
        || name.starts_with("qwen-long")
    {
        return 1_000_000;
    }
    if name.starts_with("qwen-max")
        || name.starts_with("mistral-small")
        || name.starts_with("mixtral")
        || name.starts_with("moonshot-v1-32k")
    {
        return 32_768;
    }
    if name.starts_with("moonshot-v1-128k")
        || name.starts_with("deepseek-")
        || name == "deepseek"
        || name.starts_with("qwen3")
        || name.starts_with("qwen-3")
        || name.starts_with("qwen2.5")
        || name.starts_with("qwen-2.5")
        || name.starts_with("qwen-plus")
        || name.starts_with("qwen-turbo")
        || name.starts_with("qwq")
        || name.starts_with("glm-4")
        || name.starts_with("kimi")
        || name.starts_with("minimax")
        || name.starts_with("abab")
        || name.starts_with("llama-3.1")
        || name.starts_with("llama-3.2")
        || name.starts_with("llama-3.3")
        || name.starts_with("llama-4")
        || name.starts_with("mistral-large")
        || name.starts_with("codestral")
    {
        return 128_000;
    }
    if name.starts_with("moonshot-v1-8k") || name.starts_with("llama-3") {
        return 8_192;
    }

    DEFAULT_CONTEXT_WINDOW_TOKENS
}

#[cfg(test)]
mod tests {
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
            resolve_model_context_window(
                ProtocolKind::OpenAiChatCompletions,
                "google/gemini-2.5-pro"
            ),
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
            resolve_model_context_window(
                ProtocolKind::OpenAiChatCompletions,
                "kimi-k2-0711-preview"
            ),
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
            resolve_model_context_window(
                ProtocolKind::OpenAiChatCompletions,
                "llama-3-8b-instruct"
            ),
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
}
