//! 水平衡（water-filling）文本预算分配与 UTF-8 安全截断兜底。

use agent_core::{ContentBlock, Message, SystemPrompt, ToolDefinition, ToolResultContent};

use crate::estimate::{
    ImageTokenContext, estimate_request_tokens_for, estimate_text_tokens,
    take_utf8_prefix_within_tokens,
};

use super::{COMPACT_TRUNCATION_NOTICE, TRUNCATION_NOTICE};

/// 按水平衡（water-filling）把总文本预算分配给多个文本槽位：短文本原样保留，长文本均分剩余预算。
fn allocate_text_budgets(current_tokens: &[u64], total_budget: u64) -> Vec<u64> {
    let n = current_tokens.len();
    if n == 0 {
        return Vec::new();
    }
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&idx| (current_tokens[idx], idx));

    let mut alloc = vec![0u64; n];
    let mut remaining_budget = total_budget;
    let mut remaining_slots = n as u64;

    for idx in order {
        let share = remaining_budget / remaining_slots;
        let grant = current_tokens[idx].min(share);
        alloc[idx] = grant;
        remaining_budget = remaining_budget.saturating_sub(grant);
        remaining_slots = remaining_slots.saturating_sub(1);
    }
    alloc
}

fn truncate_text_to_token_budget(text: &str, max_tokens: u64, preserve_non_empty: bool) -> String {
    if estimate_text_tokens(text) <= max_tokens {
        return text.to_owned();
    }

    let full_notice_tokens = estimate_text_tokens(TRUNCATION_NOTICE);
    let compact_notice_tokens = estimate_text_tokens(COMPACT_TRUNCATION_NOTICE);

    if max_tokens > full_notice_tokens {
        let prefix = take_utf8_prefix_within_tokens(text, max_tokens - full_notice_tokens);
        return format!("{prefix}{TRUNCATION_NOTICE}");
    }
    if max_tokens >= compact_notice_tokens {
        let prefix = take_utf8_prefix_within_tokens(text, max_tokens - compact_notice_tokens);
        return format!("{prefix}{COMPACT_TRUNCATION_NOTICE}");
    }

    if preserve_non_empty {
        let prefix = take_utf8_prefix_within_tokens(text, max_tokens);
        if !prefix.is_empty() {
            return prefix.to_owned();
        }
        // 即使预算低至 0/1 token 且首字符为多字节中文/Emoji，也至少保留首个完整字符，绝不产生空串。
        return text
            .chars()
            .next()
            .map(|ch| ch.to_string())
            .unwrap_or_default();
    }

    COMPACT_TRUNCATION_NOTICE.to_owned()
}

pub(super) fn try_truncate_latest_group_tool_results(
    anchor_user: &Message,
    mut latest_group: Vec<Message>,
    system: Option<&SystemPrompt>,
    tools: &[ToolDefinition],
    input_budget: u64,
    img_ctx: Option<ImageTokenContext<'_>>,
) -> Option<Vec<Message>> {
    // 收集最新组内全部 ToolResultContent::Text 槽位长度。
    let mut slot_tokens: Vec<u64> = Vec::new();
    for msg in &latest_group {
        for block in &msg.content {
            if let ContentBlock::ToolResult { content, .. } = block {
                for item in content {
                    if let ToolResultContent::Text(text) = item {
                        slot_tokens.push(estimate_text_tokens(text));
                    }
                }
            }
        }
    }

    if slot_tokens.is_empty() {
        return None;
    }

    // 计算把全部 ToolResult::Text 置空后的固定底座占用。
    let mut skeleton_messages = Vec::with_capacity(1 + latest_group.len());
    skeleton_messages.push(anchor_user.clone());
    for msg in &latest_group {
        let mut cloned = msg.clone();
        for block in &mut cloned.content {
            if let ContentBlock::ToolResult { content, .. } = block {
                for item in content {
                    if let ToolResultContent::Text(text) = item {
                        text.clear();
                    }
                }
            }
        }
        skeleton_messages.push(cloned);
    }

    let base_tokens = estimate_request_tokens_for(system, tools, &skeleton_messages, img_ctx);
    if base_tokens > input_budget {
        return None;
    }

    let available_for_texts = input_budget.saturating_sub(base_tokens);
    let budgets = allocate_text_budgets(&slot_tokens, available_for_texts);

    let mut slot_idx = 0usize;
    for msg in &mut latest_group {
        for block in &mut msg.content {
            if let ContentBlock::ToolResult { content, .. } = block {
                for item in content {
                    if let ToolResultContent::Text(text) = item {
                        let grant = budgets[slot_idx];
                        *text = truncate_text_to_token_budget(text, grant, false);
                        slot_idx += 1;
                    }
                }
            }
        }
    }

    let mut candidate = Vec::with_capacity(1 + latest_group.len());
    candidate.push(anchor_user.clone());
    candidate.extend(latest_group.iter().cloned());
    if estimate_request_tokens_for(system, tools, &candidate, img_ctx) <= input_budget {
        Some(latest_group)
    } else {
        None
    }
}

pub(super) fn truncate_anchor_user_to_budget(
    mut anchor_user: Message,
    system: Option<&SystemPrompt>,
    tools: &[ToolDefinition],
    input_budget: u64,
    img_ctx: Option<ImageTokenContext<'_>>,
) -> Message {
    if estimate_request_tokens_for(system, tools, std::slice::from_ref(&anchor_user), img_ctx)
        <= input_budget
    {
        return anchor_user;
    }

    let mut slot_tokens: Vec<u64> = Vec::new();
    for block in &anchor_user.content {
        if let ContentBlock::Text { text } = block
            && !text.is_empty()
        {
            slot_tokens.push(estimate_text_tokens(text));
        }
    }

    if slot_tokens.is_empty() {
        return anchor_user;
    }

    let mut skeleton = anchor_user.clone();
    for block in &mut skeleton.content {
        if let ContentBlock::Text { text } = block {
            text.clear();
        }
    }

    let base_tokens = estimate_request_tokens_for(system, tools, &[skeleton], img_ctx);
    let available = input_budget.saturating_sub(base_tokens);
    let budgets = allocate_text_budgets(&slot_tokens, available);

    let mut slot_idx = 0usize;
    for block in &mut anchor_user.content {
        if let ContentBlock::Text { text } = block
            && !text.is_empty()
        {
            let grant = budgets[slot_idx];
            *text = truncate_text_to_token_budget(text, grant, true);
            slot_idx += 1;
        }
    }

    anchor_user
}
