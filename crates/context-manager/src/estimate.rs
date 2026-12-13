//! 离线确定性 Token 估算、六模块分布拆分与最大余额等比归一化（纯整数饱和算术，零外部依赖与网络访问）。

pub use agent_core::estimate_text_tokens;
use agent_core::{
    ContentBlock, ContextTokenBreakdown, Message, ReasoningOpaque, Role, ToolDefinition,
    ToolResultContent, tokens_from_char_counts,
};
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

/// 向下对齐至不超过 `max_bytes` 的合法 UTF-8 字符边界。
pub(crate) fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// 向上对齐至不小于 `min_bytes` 的合法 UTF-8 字符边界。
pub(crate) fn ceil_char_boundary(s: &str, min_bytes: usize) -> usize {
    if min_bytes >= s.len() {
        return s.len();
    }
    let mut idx = min_bytes;
    while idx < s.len() && !s.is_char_boundary(idx) {
        idx += 1;
    }
    idx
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

/// 沿 UTF-8 字符边界截取最大后缀，使其估算 Token 数不超过 `max_tokens`。
pub(crate) fn take_utf8_suffix_within_tokens(text: &str, max_tokens: u64) -> &str {
    if max_tokens == 0 || text.is_empty() {
        return "";
    }
    let mut ascii_chars: u64 = 0;
    let mut non_ascii_chars: u64 = 0;
    let mut start_byte: usize = text.len();

    for (byte_idx, ch) in text.char_indices().rev() {
        let next_ascii = ascii_chars.saturating_add(u64::from(ch.is_ascii()));
        let next_non_ascii = non_ascii_chars.saturating_add(u64::from(!ch.is_ascii()));
        if tokens_from_char_counts(next_ascii, next_non_ascii) > max_tokens {
            break;
        }
        ascii_chars = next_ascii;
        non_ascii_chars = next_non_ascii;
        start_byte = byte_idx;
    }
    &text[start_byte..]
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

/// 将单个内容块按 `(conversation, tool_io, media)` 精确拆分，三者之和严格等于该块总估算。
fn estimate_block_module_tokens(block: &ContentBlock) -> (u64, u64, u64) {
    match block {
        ContentBlock::Text { text } => (
            BLOCK_OVERHEAD_TOKENS.saturating_add(estimate_text_tokens(text)),
            0,
            0,
        ),
        // 图片与引用锚点按固定视觉 token 常量估算，绝不读取 Base64、URL 或文件长度以免撑爆窗口。
        ContentBlock::Image { .. } | ContentBlock::ImageRef { .. } => (
            0,
            0,
            BLOCK_OVERHEAD_TOKENS.saturating_add(IMAGE_TOKEN_ESTIMATE),
        ),
        ContentBlock::ToolUse { id, name, input } => (
            0,
            BLOCK_OVERHEAD_TOKENS
                .saturating_add(TOOL_USE_OVERHEAD_TOKENS)
                .saturating_add(estimate_text_tokens(id))
                .saturating_add(estimate_text_tokens(name))
                .saturating_add(estimate_json_tokens(input)),
            0,
        ),
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error: _,
        } => {
            let mut tool_io = BLOCK_OVERHEAD_TOKENS
                .saturating_add(TOOL_RESULT_OVERHEAD_TOKENS)
                .saturating_add(estimate_text_tokens(tool_use_id));
            let mut media = 0u64;
            for item in content {
                match item {
                    ToolResultContent::Text(text) => {
                        tool_io = tool_io.saturating_add(estimate_text_tokens(text));
                    }
                    ToolResultContent::Image(_) | ToolResultContent::ImageRef(_) => {
                        media = media.saturating_add(IMAGE_TOKEN_ESTIMATE);
                    }
                }
            }
            (0, tool_io, media)
        }
        ContentBlock::Thinking { text, opaque } => (
            BLOCK_OVERHEAD_TOKENS
                .saturating_add(THINKING_OVERHEAD_TOKENS)
                .saturating_add(estimate_text_tokens(text))
                .saturating_add(opaque.as_ref().map_or(0, estimate_opaque_tokens)),
            0,
            0,
        ),
        ContentBlock::RedactedThinking { opaque } => (
            BLOCK_OVERHEAD_TOKENS
                .saturating_add(THINKING_OVERHEAD_TOKENS)
                .saturating_add(estimate_opaque_tokens(opaque)),
            0,
            0,
        ),
    }
}

fn estimate_block_tokens(block: &ContentBlock) -> u64 {
    let (conv, tool_io, media) = estimate_block_module_tokens(block);
    conv.saturating_add(tool_io).saturating_add(media)
}

/// 将单条非摘要消息拆分为 `(conversation, tool_io, media)`，并把 `MESSAGE_OVERHEAD_TOKENS` 归入已非零类别以免污染 0 值模块。
fn estimate_message_module_tokens(message: &Message) -> (u64, u64, u64) {
    let mut conv = 0u64;
    let mut tool_io = 0u64;
    let mut media = 0u64;
    for block in &message.content {
        let (c, t, m) = estimate_block_module_tokens(block);
        conv = conv.saturating_add(c);
        tool_io = tool_io.saturating_add(t);
        media = media.saturating_add(m);
    }
    if conv > 0 {
        conv = conv.saturating_add(MESSAGE_OVERHEAD_TOKENS);
    } else if tool_io > 0 {
        tool_io = tool_io.saturating_add(MESSAGE_OVERHEAD_TOKENS);
    } else if media > 0 {
        media = media.saturating_add(MESSAGE_OVERHEAD_TOKENS);
    } else if message.role == Role::Tool {
        tool_io = tool_io.saturating_add(MESSAGE_OVERHEAD_TOKENS);
    } else {
        conv = conv.saturating_add(MESSAGE_OVERHEAD_TOKENS);
    }
    (conv, tool_io, media)
}

pub(crate) fn estimate_system_tokens(system: Option<&str>) -> u64 {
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

pub(crate) fn estimate_tools_tokens(tools: &[ToolDefinition]) -> u64 {
    tools.iter().fold(0u64, |acc, tool| {
        acc.saturating_add(estimate_tool_definition_tokens(tool))
    })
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
    REQUEST_OVERHEAD_TOKENS
        .saturating_add(estimate_system_tokens(system))
        .saturating_add(estimate_tools_tokens(tools))
        .saturating_add(estimate_messages_tokens(messages))
}

/// 计算 `Estimated` 模式下的六模块估算分布：
/// 无消息时不额外分摊请求头；有消息时 6 项总和精确对齐 `estimate_request_tokens`，且不污染原本为 0 的模块。
pub(crate) fn compute_estimated_breakdown(
    system: Option<&str>,
    tools: &[ToolDefinition],
    messages: &[Message],
    has_leading_summary: bool,
) -> ContextTokenBreakdown {
    let system_tokens = estimate_system_tokens(system);
    let tools_tokens = estimate_tools_tokens(tools);
    if messages.is_empty() {
        return ContextTokenBreakdown {
            system_tokens,
            tools_tokens,
            ..ContextTokenBreakdown::default()
        };
    }

    let mut summary_tokens = 0u64;
    let mut conversation_tokens = 0u64;
    let mut tool_io_tokens = 0u64;
    let mut media_tokens = 0u64;

    for (idx, msg) in messages.iter().enumerate() {
        if idx == 0 && has_leading_summary {
            summary_tokens = summary_tokens.saturating_add(estimate_message_tokens(msg));
        } else {
            let (c, t, m) = estimate_message_module_tokens(msg);
            conversation_tokens = conversation_tokens.saturating_add(c);
            tool_io_tokens = tool_io_tokens.saturating_add(t);
            media_tokens = media_tokens.saturating_add(m);
        }
    }

    if conversation_tokens > 0 {
        conversation_tokens = conversation_tokens.saturating_add(REQUEST_OVERHEAD_TOKENS);
    } else if tool_io_tokens > 0 {
        tool_io_tokens = tool_io_tokens.saturating_add(REQUEST_OVERHEAD_TOKENS);
    } else if media_tokens > 0 {
        media_tokens = media_tokens.saturating_add(REQUEST_OVERHEAD_TOKENS);
    } else if summary_tokens > 0 {
        summary_tokens = summary_tokens.saturating_add(REQUEST_OVERHEAD_TOKENS);
    } else {
        conversation_tokens = conversation_tokens.saturating_add(REQUEST_OVERHEAD_TOKENS);
    }

    ContextTokenBreakdown {
        system_tokens,
        tools_tokens,
        summary_tokens,
        conversation_tokens,
        tool_io_tokens,
        media_tokens,
    }
}

/// 纯 `u128` 整数最大余额（Hamilton）等比归一化：
/// 将本地估算 6 模块权重映射到真实/混合总量 `target_used`，严格守恒总和、保持 0 值项恒 0 且单调保序。
pub(crate) fn normalize_breakdown_to_total(
    raw: ContextTokenBreakdown,
    target_used: u64,
) -> ContextTokenBreakdown {
    if target_used == 0 {
        return ContextTokenBreakdown::default();
    }

    let raw_vals = [
        raw.system_tokens,
        raw.tools_tokens,
        raw.summary_tokens,
        raw.conversation_tokens,
        raw.tool_io_tokens,
        raw.media_tokens,
    ];
    let raw_total: u128 = raw_vals.iter().map(|&v| u128::from(v)).sum();
    if raw_total == 0 {
        return ContextTokenBreakdown {
            conversation_tokens: target_used,
            ..ContextTokenBreakdown::default()
        };
    }
    let target = u128::from(target_used);
    if raw_total == target {
        return raw;
    }

    let mut floors = [0u64; 6];
    let mut remainders = [0u128; 6];
    let mut floor_sum = 0u64;

    for i in 0..6 {
        let numerator = u128::from(raw_vals[i]) * target;
        let floor = u64::try_from(numerator / raw_total).unwrap_or(u64::MAX);
        floors[i] = floor;
        remainders[i] = numerator % raw_total;
        floor_sum = floor_sum.saturating_add(floor);
    }

    let leftover = usize::try_from(target_used.saturating_sub(floor_sum)).unwrap_or(0);
    if leftover > 0 {
        let mut candidates: Vec<usize> = (0..6).filter(|&i| raw_vals[i] > 0).collect();
        candidates.sort_by(|&a, &b| {
            remainders[b]
                .cmp(&remainders[a])
                .then_with(|| raw_vals[b].cmp(&raw_vals[a]))
                .then_with(|| a.cmp(&b))
        });
        for idx in candidates.into_iter().take(leftover) {
            floors[idx] = floors[idx].saturating_add(1);
        }
    }

    ContextTokenBreakdown {
        system_tokens: floors[0],
        tools_tokens: floors[1],
        summary_tokens: floors[2],
        conversation_tokens: floors[3],
        tool_io_tokens: floors[4],
        media_tokens: floors[5],
    }
}

#[cfg(test)]
#[path = "tests/estimate.rs"]
mod tests;
