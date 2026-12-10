//! 第 3 层确定性兜底与协议不变量清洗：两级裁剪（旧轮次 -> 末轮原子工具组）+ UTF-8 安全截断。

mod sanitize;
mod truncate;

#[cfg(test)]
mod tests;

use agent_core::{Message, ToolDefinition};

use crate::estimate::{estimate_message_tokens, estimate_messages_tokens, estimate_request_tokens};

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

/// 对已经过协议清洗与第 1 层微裁剪的消息列表执行第 3 层两级硬裁剪与 UTF-8 安全截断兜底。
pub(crate) fn apply_hard_truncate(
    cleaned: Vec<Message>,
    system: Option<&str>,
    tools: &[ToolDefinition],
    input_budget: u64,
) -> Vec<Message> {
    if cleaned.is_empty() {
        return Vec::new();
    }
    let fixed_tokens = estimate_request_tokens(system, tools, &[]);
    if fixed_tokens.saturating_add(estimate_messages_tokens(&cleaned)) <= input_budget {
        return cleaned;
    }

    // 第 1 级：按有效 User 锚点划分完整用户轮次，从最旧轮次整轮丢弃，始终保留末轮。
    let mut turns = split_into_user_turns(cleaned);
    let turn_costs: Vec<u64> = turns.iter().map(|t| estimate_messages_tokens(t)).collect();
    let mut suffix_tokens: u64 = turn_costs.iter().copied().fold(0u64, u64::saturating_add);
    let mut start_turn = 0usize;
    while start_turn + 1 < turns.len() && fixed_tokens.saturating_add(suffix_tokens) > input_budget
    {
        suffix_tokens = suffix_tokens.saturating_sub(turn_costs[start_turn]);
        start_turn += 1;
    }

    if fixed_tokens.saturating_add(suffix_tokens) <= input_budget {
        return turns.drain(start_turn..).flatten().collect();
    }

    // 第 2 级：固定保留末轮首条 User 锚点，按原子组从旧到新丢弃。
    let Some(mut last_turn) = turns.pop() else {
        return Vec::new();
    };
    let anchor_user = last_turn.remove(0);
    let anchor_tokens = estimate_message_tokens(&anchor_user);
    let mut tail_groups = partition_tail_groups(last_turn);

    if tail_groups.is_empty() {
        return vec![truncate_anchor_user_to_budget(
            anchor_user,
            system,
            tools,
            input_budget,
        )];
    }

    let group_costs: Vec<u64> = tail_groups
        .iter()
        .map(|g| estimate_messages_tokens(g))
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
        return kept;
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
        )
    {
        let mut kept = Vec::with_capacity(1 + truncated_group.len());
        kept.push(anchor_user);
        kept.extend(truncated_group);
        return kept;
    }

    vec![truncate_anchor_user_to_budget(
        anchor_user,
        system,
        tools,
        input_budget,
    )]
}
