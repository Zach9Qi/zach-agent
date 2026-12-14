//! 第 3 层确定性兜底与协议不变量清洗：两级裁剪（旧轮次 -> 末轮原子工具组）+ UTF-8 安全截断。

mod sanitize;
mod truncate;

#[cfg(test)]
mod tests;

use agent_core::{Message, SystemPrompt, ToolDefinition};

use crate::estimate::{
    ImageTokenContext, estimate_message_tokens_for, estimate_messages_tokens_for,
    estimate_request_tokens_for,
};

pub(crate) use sanitize::{
    SequencedMessage, has_tool_use, is_tool_result_carrier, is_valid_user_anchor,
    sanitize_sequenced_history,
};
use sanitize::{partition_tail_groups, split_into_user_turns};
use truncate::{truncate_anchor_user_to_budget, try_truncate_latest_group_tool_results};

/// 第 3 层标准截断提示后缀。
pub const TRUNCATION_NOTICE: &str = "\n...[内容已按上下文预算截断]";
/// 极小预算下的紧凑截断提示后缀。
pub const COMPACT_TRUNCATION_NOTICE: &str = "[已截断]";

/// 第 3 层硬裁剪结果（附带原首条消息是否保留的精确结构标记，供摘要锚点归类使用）。
pub(crate) struct HardTruncateResult {
    pub messages: Vec<Message>,
    pub kept_first_message: bool,
}

/// 对已经过协议清洗与第 1 层微裁剪的消息列表执行第 3 层两级硬裁剪与 UTF-8 安全截断兜底，并返回原首条消息保留状态。
pub(crate) fn apply_hard_truncate_with_origin(
    cleaned: Vec<Message>,
    system: Option<&SystemPrompt>,
    tools: &[ToolDefinition],
    input_budget: u64,
    img_ctx: Option<ImageTokenContext<'_>>,
) -> HardTruncateResult {
    if cleaned.is_empty() {
        return HardTruncateResult {
            messages: Vec::new(),
            kept_first_message: false,
        };
    }
    let fixed_tokens = estimate_request_tokens_for(system, tools, &[], img_ctx);
    if fixed_tokens.saturating_add(estimate_messages_tokens_for(&cleaned, img_ctx)) <= input_budget
    {
        return HardTruncateResult {
            messages: cleaned,
            kept_first_message: true,
        };
    }

    // 第 1 级：按有效 User 锚点划分完整用户轮次，从最旧轮次整轮丢弃，始终保留末轮。
    let mut turns = split_into_user_turns(cleaned);
    let total_turns = turns.len();
    let turn_costs: Vec<u64> = turns
        .iter()
        .map(|t| estimate_messages_tokens_for(t, img_ctx))
        .collect();
    let mut suffix_tokens: u64 = turn_costs.iter().copied().fold(0u64, u64::saturating_add);
    let mut start_turn = 0usize;
    while start_turn + 1 < turns.len() && fixed_tokens.saturating_add(suffix_tokens) > input_budget
    {
        suffix_tokens = suffix_tokens.saturating_sub(turn_costs[start_turn]);
        start_turn += 1;
    }

    if fixed_tokens.saturating_add(suffix_tokens) <= input_budget {
        return HardTruncateResult {
            messages: turns.drain(start_turn..).flatten().collect(),
            kept_first_message: start_turn == 0,
        };
    }

    // 第 2 级：固定保留末轮首条 User 锚点，按原子组从旧到新丢弃；仅当原历史总共只有 1 轮时末轮锚点即原首条消息。
    let kept_first_message = total_turns == 1;
    let Some(mut last_turn) = turns.pop() else {
        return HardTruncateResult {
            messages: Vec::new(),
            kept_first_message: false,
        };
    };
    let anchor_user = last_turn.remove(0);
    let anchor_tokens = estimate_message_tokens_for(&anchor_user, img_ctx);
    let mut tail_groups = partition_tail_groups(last_turn);

    if tail_groups.is_empty() {
        return HardTruncateResult {
            messages: vec![truncate_anchor_user_to_budget(
                anchor_user,
                system,
                tools,
                input_budget,
                img_ctx,
            )],
            kept_first_message,
        };
    }

    let group_costs: Vec<u64> = tail_groups
        .iter()
        .map(|g| estimate_messages_tokens_for(g, img_ctx))
        .collect();
    let mut tail_tokens: u64 = group_costs.iter().copied().fold(0u64, u64::saturating_add);
    let mut start_group = 0usize;
    while start_group + 1 < tail_groups.len()
        && fixed_tokens
            .saturating_add(anchor_tokens)
            .saturating_add(tail_tokens)
            > input_budget
    {
        tail_tokens = tail_tokens.saturating_sub(group_costs[start_group]);
        start_group += 1;
    }

    let tail_total = fixed_tokens
        .saturating_add(anchor_tokens)
        .saturating_add(tail_tokens);
    if tail_total <= input_budget {
        let mut kept = Vec::with_capacity(1 + tail_groups.len() - start_group);
        kept.push(anchor_user);
        kept.extend(tail_groups.drain(start_group..).flatten());
        return HardTruncateResult {
            messages: kept,
            kept_first_message,
        };
    }

    // 仅剩 [anchor_user, 最新组] 仍超限 -> 先尝试安全截断最新组 ToolResult 文本；
    // 若仍超限，则整组丢弃最新组退回 [anchor_user] 并对其 Text 安全截断，保底返回最小合法单元。
    if let Some(latest_group) = tail_groups.pop()
        && let Some(truncated_group) = try_truncate_latest_group_tool_results(
            &anchor_user,
            latest_group,
            system,
            tools,
            input_budget,
            img_ctx,
        )
    {
        let mut kept = Vec::with_capacity(1 + truncated_group.len());
        kept.push(anchor_user);
        kept.extend(truncated_group);
        return HardTruncateResult {
            messages: kept,
            kept_first_message,
        };
    }

    HardTruncateResult {
        messages: vec![truncate_anchor_user_to_budget(
            anchor_user,
            system,
            tools,
            input_budget,
            img_ctx,
        )],
        kept_first_message,
    }
}
