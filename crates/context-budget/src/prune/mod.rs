//! 协议不变量预处理、两级裁剪（旧轮次 -> 末轮原子工具组）与 UTF-8 安全截断兜底。

mod sanitize;
mod truncate;

#[cfg(test)]
mod tests;

use agent_core::{
    ContextInput, ContextTelemetry, ContextUsageSource, CoreError, Message, PreparedContext,
};

use crate::budget::{ContextBudgetConfig, compute_input_budget};
use crate::estimate::{estimate_message_tokens, estimate_messages_tokens, estimate_request_tokens};

use sanitize::{partition_tail_groups, sanitize_history, split_into_user_turns};
use truncate::{truncate_anchor_user_to_budget, try_truncate_latest_group_tool_results};

/// 标准截断提示后缀。
pub const TRUNCATION_NOTICE: &str = "\n...[内容已按上下文预算截断]";
/// 极小预算下的紧凑截断提示后缀。
pub const COMPACT_TRUNCATION_NOTICE: &str = "[已截断]";

fn make_telemetry(
    window: u64,
    input_budget: u64,
    used_tokens: u64,
    applied_hard_truncate: bool,
) -> ContextTelemetry {
    ContextTelemetry {
        used_tokens,
        window_tokens: window,
        input_budget_tokens: input_budget,
        auto_compact_threshold_tokens: 0,
        usage_source: ContextUsageSource::Estimated,
        compaction_recommended: false,
        applied_micro_prune: false,
        applied_hard_truncate,
    }
}

/// 四阶段确定性上下文准备与裁剪主入口。
pub(crate) fn prepare_context(
    config: &ContextBudgetConfig,
    input: ContextInput,
) -> Result<PreparedContext, CoreError> {
    // 阶段 1：参数与配置非零校验（即使历史为空也必须先校验窗口合法性）。
    let window = input
        .max_context_tokens
        .unwrap_or(config.default_context_window);
    let effective_config = match input.max_output_tokens {
        Some(max_output_tokens) => ContextBudgetConfig {
            output_reserve_tokens: max_output_tokens,
            ..config.clone()
        },
        None => config.clone(),
    };
    let input_budget = compute_input_budget(window, &effective_config)?;

    let ContextInput {
        system,
        history,
        tools,
        ..
    } = input;
    let raw_messages: Vec<Message> = history.into_iter().map(|item| item.message).collect();
    let fixed_tokens = estimate_request_tokens(system.as_deref(), &tools, &[]);

    if raw_messages.is_empty() {
        return Ok(PreparedContext {
            system,
            messages: Vec::new(),
            telemetry: make_telemetry(window, input_budget, fixed_tokens, false),
        });
    }

    // 阶段 2：协议不变量预处理（剥离孤立/残缺工具块、空消息及首条有效 User 锚点前的前导碎片）。
    let cleaned = sanitize_history(raw_messages);
    if cleaned.is_empty() {
        return Ok(PreparedContext {
            system,
            messages: Vec::new(),
            telemetry: make_telemetry(window, input_budget, fixed_tokens, false),
        });
    }

    let total_tokens = fixed_tokens.saturating_add(estimate_messages_tokens(&cleaned));
    if total_tokens <= input_budget {
        return Ok(PreparedContext {
            system,
            messages: cleaned,
            telemetry: make_telemetry(window, input_budget, total_tokens, false),
        });
    }

    // 阶段 3 第 1 级：按有效 User 锚点划分完整用户轮次，从最旧轮次整轮丢弃，始终保留末轮。
    let mut turns = split_into_user_turns(cleaned);
    let turn_costs: Vec<u64> = turns.iter().map(|t| estimate_messages_tokens(t)).collect();
    let mut suffix_tokens: u64 = turn_costs.iter().copied().fold(0u64, u64::saturating_add);
    let mut start_turn = 0usize;
    while start_turn + 1 < turns.len() && fixed_tokens.saturating_add(suffix_tokens) > input_budget
    {
        suffix_tokens = suffix_tokens.saturating_sub(turn_costs[start_turn]);
        start_turn += 1;
    }

    let kept_tokens = fixed_tokens.saturating_add(suffix_tokens);
    if kept_tokens <= input_budget {
        let kept: Vec<Message> = turns.drain(start_turn..).flatten().collect();
        return Ok(PreparedContext {
            system,
            messages: kept,
            telemetry: make_telemetry(window, input_budget, kept_tokens, true),
        });
    }

    // 仅剩末轮仍超预算 -> 阶段 3 第 2 级：固定保留末轮首条 User 锚点，按原子组从旧到新丢弃。
    let Some(mut last_turn) = turns.pop() else {
        return Ok(PreparedContext {
            system,
            messages: Vec::new(),
            telemetry: make_telemetry(window, input_budget, fixed_tokens, true),
        });
    };
    let anchor_user = last_turn.remove(0);
    let anchor_tokens = estimate_message_tokens(&anchor_user);
    let mut tail_groups = partition_tail_groups(last_turn);

    if tail_groups.is_empty() {
        let final_anchor =
            truncate_anchor_user_to_budget(anchor_user, system.as_deref(), &tools, input_budget);
        let used = fixed_tokens.saturating_add(estimate_message_tokens(&final_anchor));
        return Ok(PreparedContext {
            system,
            messages: vec![final_anchor],
            telemetry: make_telemetry(window, input_budget, used, true),
        });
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
        return Ok(PreparedContext {
            system,
            messages: kept,
            telemetry: make_telemetry(window, input_budget, tail_total, true),
        });
    }

    // 阶段 4：仅剩 [anchor_user, 最新组] 仍超限 -> 先尝试安全截断最新组 ToolResult 文本；
    // 若仍超限，则整组丢弃最新组退回 [anchor_user] 并对其 Text 安全截断，保底返回最小合法单元。
    if let Some(latest_group) = tail_groups.pop()
        && let Some(truncated_group) = try_truncate_latest_group_tool_results(
            &anchor_user,
            latest_group,
            system.as_deref(),
            &tools,
            input_budget,
        )
    {
        let mut kept = Vec::with_capacity(1 + truncated_group.len());
        kept.push(anchor_user);
        kept.extend(truncated_group);
        let used = fixed_tokens.saturating_add(estimate_messages_tokens(&kept));
        return Ok(PreparedContext {
            system,
            messages: kept,
            telemetry: make_telemetry(window, input_budget, used, true),
        });
    }

    let final_anchor =
        truncate_anchor_user_to_budget(anchor_user, system.as_deref(), &tools, input_budget);
    let used = fixed_tokens.saturating_add(estimate_message_tokens(&final_anchor));
    Ok(PreparedContext {
        system,
        messages: vec![final_anchor],
        telemetry: make_telemetry(window, input_budget, used, true),
    })
}
