//! 离线确定性 Token 估算器（纯整数饱和算术，零外部依赖与网络访问）。

use agent_core::{ContentBlock, Message, ReasoningOpaque, ToolDefinition, ToolResultContent};
use serde_json::Value;

pub const REQUEST_OVERHEAD_TOKENS: u64 = 8;
pub const SYSTEM_OVERHEAD_TOKENS: u64 = 4;
pub const MESSAGE_OVERHEAD_TOKENS: u64 = 4;
pub const BLOCK_OVERHEAD_TOKENS: u64 = 2;
pub const TOOL_DEF_OVERHEAD_TOKENS: u64 = 16;
pub const TOOL_USE_OVERHEAD_TOKENS: u64 = 12;
pub const TOOL_RESULT_OVERHEAD_TOKENS: u64 = 8;
pub const THINKING_OVERHEAD_TOKENS: u64 = 4;
pub const OPAQUE_OVERHEAD_TOKENS: u64 = 4;
pub const IMAGE_TOKEN_ESTIMATE: u64 = 1_600;

/// 单一字符计数到 Token 数的纯整数公式（ASCII 每 4 字符向上取整计 1 token，非 ASCII 每字符计 2 tokens）。
const fn tokens_from_char_counts(ascii_chars: u64, non_ascii_chars: u64) -> u64 {
    ascii_chars
        .div_ceil(4)
        .saturating_add(non_ascii_chars.saturating_mul(2))
}

/// 估算纯文本的 Token 数（ASCII 每 4 字符向上取整计 1 token，非 ASCII 每字符计 2 tokens）。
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

/// 沿 UTF-8 字符边界截取最大前缀，使其估算 Token 数不超过 `max_tokens`。
pub(crate) fn take_utf8_prefix_within_tokens(text: &str, max_tokens: u64) -> &str {
    if max_tokens == 0 || text.is_empty() {
        return "";
    }
    let mut ascii_chars: u64 = 0;
    let mut non_ascii_chars: u64 = 0;
    let mut end_byte: usize = 0;

    for (byte_idx, ch) in text.char_indices() {
        let next_ascii = ascii_chars.saturating_add(u64::from(ch.is_ascii()));
        let next_non_ascii = non_ascii_chars.saturating_add(u64::from(!ch.is_ascii()));
        if tokens_from_char_counts(next_ascii, next_non_ascii) > max_tokens {
            break;
        }
        ascii_chars = next_ascii;
        non_ascii_chars = next_non_ascii;
        end_byte = byte_idx + ch.len_utf8();
    }
    &text[..end_byte]
}

fn estimate_json_tokens(value: &Value) -> u64 {
    serde_json::to_string(value)
        .map(|serialized| estimate_text_tokens(&serialized))
        .unwrap_or(0)
}

fn estimate_opaque_tokens(opaque: &ReasoningOpaque) -> u64 {
    let payload_tokens = estimate_text_tokens(&opaque.payload);
    let item_id_tokens = opaque.item_id.as_deref().map_or(0, estimate_text_tokens);
    OPAQUE_OVERHEAD_TOKENS
        .saturating_add(payload_tokens)
        .saturating_add(item_id_tokens)
}

fn estimate_block_tokens(block: &ContentBlock) -> u64 {
    let body = match block {
        ContentBlock::Text { text } => estimate_text_tokens(text),
        // 图片按固定视觉 token 常量估算，绝不读取 Base64 或 URL 长度以免单图撑爆窗口。
        ContentBlock::Image { .. } => IMAGE_TOKEN_ESTIMATE,
        ContentBlock::ToolUse { id, name, input } => TOOL_USE_OVERHEAD_TOKENS
            .saturating_add(estimate_text_tokens(id))
            .saturating_add(estimate_text_tokens(name))
            .saturating_add(estimate_json_tokens(input)),
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error: _,
        } => {
            let mut total =
                TOOL_RESULT_OVERHEAD_TOKENS.saturating_add(estimate_text_tokens(tool_use_id));
            for item in content {
                let item_tokens = match item {
                    ToolResultContent::Text(text) => estimate_text_tokens(text),
                    ToolResultContent::Image(_) => IMAGE_TOKEN_ESTIMATE,
                };
                total = total.saturating_add(item_tokens);
            }
            total
        }
        ContentBlock::Thinking { text, opaque } => THINKING_OVERHEAD_TOKENS
            .saturating_add(estimate_text_tokens(text))
            .saturating_add(opaque.as_ref().map_or(0, estimate_opaque_tokens)),
        ContentBlock::RedactedThinking { opaque } => {
            THINKING_OVERHEAD_TOKENS.saturating_add(estimate_opaque_tokens(opaque))
        }
    };
    BLOCK_OVERHEAD_TOKENS.saturating_add(body)
}

fn estimate_system_tokens(system: Option<&str>) -> u64 {
    match system {
        Some(text) if !text.is_empty() => {
            SYSTEM_OVERHEAD_TOKENS.saturating_add(estimate_text_tokens(text))
        }
        _ => 0,
    }
}

fn estimate_tool_definition_tokens(tool: &ToolDefinition) -> u64 {
    TOOL_DEF_OVERHEAD_TOKENS
        .saturating_add(estimate_text_tokens(&tool.name))
        .saturating_add(estimate_text_tokens(&tool.description))
        .saturating_add(estimate_json_tokens(&tool.input_schema))
}

/// 估算单条消息的 Token 数。
#[must_use]
pub fn estimate_message_tokens(message: &Message) -> u64 {
    message
        .content
        .iter()
        .fold(MESSAGE_OVERHEAD_TOKENS, |acc, block| {
            acc.saturating_add(estimate_block_tokens(block))
        })
}

/// 估算消息列表的累计 Token 数（与 `estimate_request_tokens` 共用同一求和口径）。
pub(crate) fn estimate_messages_tokens(messages: &[Message]) -> u64 {
    messages.iter().fold(0u64, |acc, msg| {
        acc.saturating_add(estimate_message_tokens(msg))
    })
}

/// 估算整次模型输入请求（含 `system`、`tools` 与 `messages`）的 Token 数。
#[must_use]
pub fn estimate_request_tokens(
    system: Option<&str>,
    tools: &[ToolDefinition],
    messages: &[Message],
) -> u64 {
    let mut total = REQUEST_OVERHEAD_TOKENS.saturating_add(estimate_system_tokens(system));
    for tool in tools {
        total = total.saturating_add(estimate_tool_definition_tokens(tool));
    }
    total.saturating_add(estimate_messages_tokens(messages))
}

#[cfg(test)]
#[path = "tests/estimate.rs"]
mod tests;
