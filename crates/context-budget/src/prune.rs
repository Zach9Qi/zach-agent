//! 协议不变量预处理、两级裁剪（旧轮次 -> 末轮原子工具组）与 UTF-8 安全截断兜底。

use std::collections::HashSet;

use agent_core::{
    ContentBlock, ContextInput, CoreError, Message, PreparedContext, Role, ToolDefinition,
    ToolResultContent,
};

use crate::budget::{ContextBudgetConfig, compute_input_budget};
use crate::estimate::{
    REQUEST_OVERHEAD_TOKENS, estimate_message_tokens, estimate_request_tokens,
    estimate_system_tokens, estimate_text_tokens, estimate_tool_definition_tokens,
};

/// 标准截断提示后缀。
pub const TRUNCATION_NOTICE: &str = "\n...[内容已按上下文预算截断]";
/// 极小预算下的紧凑截断提示后缀。
pub const COMPACT_TRUNCATION_NOTICE: &str = "[已截断]";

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

    if history.is_empty() {
        return Ok(PreparedContext {
            system,
            messages: Vec::new(),
        });
    }

    // 阶段 2：协议不变量预处理（剥离孤立/残缺工具块、空消息及首条有效 User 锚点前的前导碎片）。
    let cleaned = sanitize_history(history);
    if cleaned.is_empty() {
        return Ok(PreparedContext {
            system,
            messages: Vec::new(),
        });
    }

    let fixed_tokens = compute_fixed_tokens(system.as_deref(), &tools);
    let total_tokens = fixed_tokens.saturating_add(sum_messages_tokens(&cleaned));
    if total_tokens <= input_budget {
        return Ok(PreparedContext {
            system,
            messages: cleaned,
        });
    }

    // 阶段 3 第 1 级：按有效 User 锚点划分完整用户轮次，从最旧轮次整轮丢弃，始终保留末轮。
    let mut turns = split_into_user_turns(cleaned);
    let turn_costs: Vec<u64> = turns.iter().map(|t| sum_messages_tokens(t)).collect();
    let mut suffix_tokens: u64 = turn_costs.iter().copied().fold(0u64, u64::saturating_add);
    let mut start_turn = 0usize;
    while start_turn + 1 < turns.len() && fixed_tokens.saturating_add(suffix_tokens) > input_budget
    {
        suffix_tokens = suffix_tokens.saturating_sub(turn_costs[start_turn]);
        start_turn += 1;
    }

    if fixed_tokens.saturating_add(suffix_tokens) <= input_budget {
        let kept: Vec<Message> = turns.drain(start_turn..).flatten().collect();
        return Ok(PreparedContext {
            system,
            messages: kept,
        });
    }

    // 仅剩末轮仍超预算 -> 阶段 3 第 2 级：固定保留末轮首条 User 锚点，按原子组从旧到新丢弃。
    let Some(mut last_turn) = turns.pop() else {
        return Ok(PreparedContext {
            system,
            messages: Vec::new(),
        });
    };
    let anchor_user = last_turn.remove(0);
    let anchor_tokens = estimate_message_tokens(&anchor_user);
    let mut tail_groups = partition_tail_groups(last_turn);

    if tail_groups.is_empty() {
        let final_anchor =
            truncate_anchor_user_to_budget(anchor_user, system.as_deref(), &tools, input_budget);
        return Ok(PreparedContext {
            system,
            messages: vec![final_anchor],
        });
    }

    let group_costs: Vec<u64> = tail_groups.iter().map(|g| sum_messages_tokens(g)).collect();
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

    if fixed_tokens
        .saturating_add(anchor_tokens)
        .saturating_add(tail_tokens)
        <= input_budget
    {
        let mut kept = Vec::with_capacity(1 + tail_groups.len() - start_group);
        kept.push(anchor_user);
        kept.extend(tail_groups.drain(start_group..).flatten());
        return Ok(PreparedContext {
            system,
            messages: kept,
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
        return Ok(PreparedContext {
            system,
            messages: kept,
        });
    }

    let final_anchor =
        truncate_anchor_user_to_budget(anchor_user, system.as_deref(), &tools, input_budget);
    Ok(PreparedContext {
        system,
        messages: vec![final_anchor],
    })
}

fn compute_fixed_tokens(system: Option<&str>, tools: &[ToolDefinition]) -> u64 {
    let mut total = REQUEST_OVERHEAD_TOKENS.saturating_add(estimate_system_tokens(system));
    for tool in tools {
        total = total.saturating_add(estimate_tool_definition_tokens(tool));
    }
    total
}

fn sum_messages_tokens(messages: &[Message]) -> u64 {
    messages.iter().fold(0u64, |acc, msg| {
        acc.saturating_add(estimate_message_tokens(msg))
    })
}

fn is_non_empty_user_content(block: &ContentBlock) -> bool {
    match block {
        ContentBlock::Text { text } => !text.is_empty(),
        ContentBlock::Image { .. } => true,
        ContentBlock::ToolUse { .. }
        | ContentBlock::ToolResult { .. }
        | ContentBlock::Thinking { .. }
        | ContentBlock::RedactedThinking { .. } => false,
    }
}

fn has_tool_result(msg: &Message) -> bool {
    msg.content
        .iter()
        .any(|b| matches!(b, ContentBlock::ToolResult { .. }))
}

fn has_tool_use(msg: &Message) -> bool {
    msg.content
        .iter()
        .any(|b| matches!(b, ContentBlock::ToolUse { .. }))
}

fn is_valid_user_anchor(msg: &Message) -> bool {
    msg.role == Role::User
        && !has_tool_result(msg)
        && msg.content.iter().any(is_non_empty_user_content)
}

fn is_tool_result_carrier(msg: &Message) -> bool {
    msg.role == Role::Tool || (msg.role == Role::User && has_tool_result(msg))
}

fn sanitize_assistant_non_tool_blocks(content: Vec<ContentBlock>) -> Vec<ContentBlock> {
    content
        .into_iter()
        .filter(|block| match block {
            ContentBlock::Text { text } => !text.is_empty(),
            ContentBlock::Thinking { text, opaque } => !text.is_empty() || opaque.is_some(),
            ContentBlock::RedactedThinking { .. } => true,
            // 助手消息中的孤立 ToolUse（无配对）与错位 Image/ToolResult 一律剔除。
            ContentBlock::ToolUse { .. }
            | ContentBlock::Image { .. }
            | ContentBlock::ToolResult { .. } => false,
        })
        .collect()
}

fn sanitize_standalone_user_blocks(content: Vec<ContentBlock>) -> Vec<ContentBlock> {
    content
        .into_iter()
        .filter(is_non_empty_user_content)
        .collect()
}

/// 协议不变量预处理：
/// 1. 仅允许 `Assistant[ToolUse]` 与紧随其后的连续工具结果消息群按 ID 严格 1:1 配对；
/// 2. 剥离孤立 `ToolResult`、缺失配对的残缺 `ToolUse`、角色错位块与空文本块，变空的消息整条移除；
/// 3. 丢弃首条有效 `User` 锚点前的全部前导碎片，保证输出要么为空要么以有效 `User` 开头。
fn sanitize_history(history: Vec<Message>) -> Vec<Message> {
    let mut cleaned: Vec<Message> = Vec::with_capacity(history.len());
    let mut idx = 0usize;

    while idx < history.len() {
        let msg = &history[idx];
        match msg.role {
            Role::Assistant if has_tool_use(msg) => {
                // 收集本条 Assistant 合法且非空的 ToolUse ID（去重）。
                let mut expected_ids: HashSet<String> = HashSet::new();
                for block in &msg.content {
                    if let ContentBlock::ToolUse { id, .. } = block
                        && !id.is_empty()
                    {
                        expected_ids.insert(id.clone());
                    }
                }

                // 向前扫描紧随其后的连续工具结果承载消息群。
                let mut cluster_end = idx + 1;
                while cluster_end < history.len() && is_tool_result_carrier(&history[cluster_end]) {
                    cluster_end += 1;
                }

                // 计算该结果群中实际出现的已匹配 ID 集合。
                let mut matched_ids: HashSet<String> = HashSet::new();
                for follower in &history[idx + 1..cluster_end] {
                    for block in &follower.content {
                        if let ContentBlock::ToolResult { tool_use_id, .. } = block
                            && expected_ids.contains(tool_use_id)
                        {
                            matched_ids.insert(tool_use_id.clone());
                        }
                    }
                }

                // 过滤 Assistant 块：保留非空文本/推理与已配对的 ToolUse（每个 ID 仅留首次出现）。
                let mut seen_use_ids: HashSet<String> = HashSet::new();
                let filtered_asst: Vec<ContentBlock> = history[idx]
                    .content
                    .iter()
                    .filter(|block| match block {
                        ContentBlock::Text { text } => !text.is_empty(),
                        ContentBlock::Thinking { text, opaque } => {
                            !text.is_empty() || opaque.is_some()
                        }
                        ContentBlock::RedactedThinking { .. } => true,
                        ContentBlock::ToolUse { id, .. } => {
                            matched_ids.contains(id) && seen_use_ids.insert(id.clone())
                        }
                        ContentBlock::Image { .. } | ContentBlock::ToolResult { .. } => false,
                    })
                    .cloned()
                    .collect();

                if !filtered_asst.is_empty() {
                    cleaned.push(Message {
                        role: Role::Assistant,
                        content: filtered_asst,
                    });
                }

                // 过滤紧随的工具结果消息群：保留已配对 ToolResult（去重），若 User 混有合法文本/图片则保留。
                let mut seen_result_ids: HashSet<String> = HashSet::new();
                for follower in &history[idx + 1..cluster_end] {
                    let filtered_content: Vec<ContentBlock> = match follower.role {
                        Role::Tool => follower
                            .content
                            .iter()
                            .filter(|block| match block {
                                ContentBlock::ToolResult { tool_use_id, .. } => {
                                    matched_ids.contains(tool_use_id)
                                        && seen_result_ids.insert(tool_use_id.clone())
                                }
                                _ => false,
                            })
                            .cloned()
                            .collect(),
                        Role::User => follower
                            .content
                            .iter()
                            .filter(|block| match block {
                                ContentBlock::ToolResult { tool_use_id, .. } => {
                                    matched_ids.contains(tool_use_id)
                                        && seen_result_ids.insert(tool_use_id.clone())
                                }
                                other => is_non_empty_user_content(other),
                            })
                            .cloned()
                            .collect(),
                        Role::Assistant => Vec::new(),
                    };

                    if !filtered_content.is_empty() {
                        cleaned.push(Message {
                            role: follower.role,
                            content: filtered_content,
                        });
                    }
                }

                idx = cluster_end;
            }
            Role::Assistant => {
                let filtered = sanitize_assistant_non_tool_blocks(msg.content.clone());
                if !filtered.is_empty() {
                    cleaned.push(Message {
                        role: Role::Assistant,
                        content: filtered,
                    });
                }
                idx += 1;
            }
            Role::User => {
                let filtered = sanitize_standalone_user_blocks(msg.content.clone());
                if !filtered.is_empty() {
                    cleaned.push(Message {
                        role: Role::User,
                        content: filtered,
                    });
                }
                idx += 1;
            }
            Role::Tool => {
                // 不紧随 Assistant[ToolUse] 的 Role::Tool 一律视为孤立结果，整条丢弃。
                idx += 1;
            }
        }
    }

    let Some(first_anchor) = cleaned.iter().position(is_valid_user_anchor) else {
        return Vec::new();
    };
    if first_anchor > 0 {
        cleaned.drain(..first_anchor);
    }
    cleaned
}

fn split_into_user_turns(messages: Vec<Message>) -> Vec<Vec<Message>> {
    let mut turns: Vec<Vec<Message>> = Vec::new();
    for msg in messages {
        if is_valid_user_anchor(&msg) || turns.is_empty() {
            turns.push(vec![msg]);
        } else if let Some(current) = turns.last_mut() {
            current.push(msg);
        }
    }
    turns
}

fn partition_tail_groups(tail: Vec<Message>) -> Vec<Vec<Message>> {
    let mut groups: Vec<Vec<Message>> = Vec::new();
    let mut iter = tail.into_iter().peekable();
    while let Some(msg) = iter.next() {
        if msg.role == Role::Assistant && has_tool_use(&msg) {
            let mut group = vec![msg];
            while let Some(next) = iter.peek() {
                if is_tool_result_carrier(next) {
                    if let Some(res_msg) = iter.next() {
                        group.push(res_msg);
                    }
                } else {
                    break;
                }
            }
            groups.push(group);
        } else {
            groups.push(vec![msg]);
        }
    }
    groups
}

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

/// 沿 UTF-8 字符边界截取最大前缀，使其估算 Token 数不超过 `max_tokens`。
fn take_utf8_prefix_within_tokens(text: &str, max_tokens: u64) -> &str {
    if max_tokens == 0 || text.is_empty() {
        return "";
    }
    let mut ascii_chars: u64 = 0;
    let mut non_ascii_chars: u64 = 0;
    let mut end_byte: usize = 0;

    for (byte_idx, ch) in text.char_indices() {
        let next_ascii = ascii_chars.saturating_add(u64::from(ch.is_ascii()));
        let next_non_ascii = non_ascii_chars.saturating_add(u64::from(!ch.is_ascii()));
        let next_tokens = next_ascii
            .div_ceil(4)
            .saturating_add(next_non_ascii.saturating_mul(2));
        if next_tokens > max_tokens {
            break;
        }
        ascii_chars = next_ascii;
        non_ascii_chars = next_non_ascii;
        end_byte = byte_idx + ch.len_utf8();
    }
    &text[..end_byte]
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

fn try_truncate_latest_group_tool_results(
    anchor_user: &Message,
    mut latest_group: Vec<Message>,
    system: Option<&str>,
    tools: &[ToolDefinition],
    input_budget: u64,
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

    let base_tokens = estimate_request_tokens(system, tools, &skeleton_messages);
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
    if estimate_request_tokens(system, tools, &candidate) <= input_budget {
        Some(latest_group)
    } else {
        None
    }
}

fn truncate_anchor_user_to_budget(
    mut anchor_user: Message,
    system: Option<&str>,
    tools: &[ToolDefinition],
    input_budget: u64,
) -> Message {
    if estimate_request_tokens(system, tools, std::slice::from_ref(&anchor_user)) <= input_budget {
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

    let base_tokens = estimate_request_tokens(system, tools, &[skeleton]);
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

#[cfg(test)]
mod tests {
    use agent_core::{
        ContentBlock, ImageSource, Message, ProtocolKind, ReasoningOpaque, Role, ToolResultContent,
    };
    use serde_json::json;

    use super::*;
    use crate::ContextBudgetPlugin;
    use crate::estimate::estimate_request_tokens;

    fn user_msg(text: &str) -> Message {
        Message {
            role: Role::User,
            content: vec![ContentBlock::Text {
                text: text.to_owned(),
            }],
        }
    }

    fn asst_msg(text: &str) -> Message {
        Message {
            role: Role::Assistant,
            content: vec![ContentBlock::Text {
                text: text.to_owned(),
            }],
        }
    }

    fn asst_tool_use(ids: &[&str]) -> Message {
        Message {
            role: Role::Assistant,
            content: ids
                .iter()
                .map(|id| ContentBlock::ToolUse {
                    id: (*id).to_owned(),
                    name: "file_read".into(),
                    input: json!({ "path": format!("{id}.txt") }),
                })
                .collect(),
        }
    }

    fn tool_result(id: &str, text: &str) -> Message {
        Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: id.to_owned(),
                content: vec![ToolResultContent::Text(text.to_owned())],
                is_error: false,
            }],
        }
    }

    fn make_input(history: Vec<Message>, max_context_tokens: Option<u64>) -> ContextInput {
        ContextInput {
            session_id: "s1".into(),
            system: Some("保持简洁".into()),
            history,
            tools: Vec::new(),
            max_context_tokens,
            max_output_tokens: None,
        }
    }

    #[test]
    fn zero_budget_or_zero_default_config_returns_invalid_input() {
        let plugin = ContextBudgetPlugin::default();
        let err = plugin
            .prepare_sync(make_input(vec![], Some(0)))
            .expect_err("Some(0) 必须返回 InvalidInput");
        assert!(matches!(err, CoreError::InvalidInput { .. }));

        let zero_cfg_plugin = ContextBudgetPlugin::new(ContextBudgetConfig {
            default_context_window: 0,
            ..ContextBudgetConfig::default()
        });
        let err = zero_cfg_plugin
            .prepare_sync(make_input(vec![user_msg("hi")], None))
            .expect_err("default_context_window == 0 必须返回 InvalidInput");
        assert!(matches!(err, CoreError::InvalidInput { .. }));
    }

    #[test]
    fn empty_or_no_valid_user_history_returns_empty_messages() {
        let plugin = ContextBudgetPlugin::default();
        let empty = plugin
            .prepare_sync(make_input(vec![], Some(2000)))
            .expect("空历史合法");
        assert!(empty.messages.is_empty());
        assert_eq!(empty.system.as_deref(), Some("保持简洁"));

        let no_user = plugin
            .prepare_sync(make_input(
                vec![asst_msg("孤立回复"), tool_result("orphan", "结果")],
                Some(2000),
            ))
            .expect("无有效 User 返回空消息");
        assert!(no_user.messages.is_empty());
    }

    #[test]
    fn sanitizes_leading_fragments_orphan_results_and_unmatched_tool_uses() {
        let plugin = ContextBudgetPlugin::default();
        let history = vec![
            asst_msg("前导助手碎片"),
            tool_result("lead_orphan", "前导孤立工具结果"),
            user_msg("有效问题"),
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Text {
                        text: "保留合法文本".into(),
                    },
                    ContentBlock::ToolUse {
                        id: "missing_res".into(),
                        name: "file_read".into(),
                        input: json!({}),
                    },
                ],
            },
            tool_result("stray_id", "无前序匹配的孤立结果"),
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::ToolUse {
                        id: "ok_1".into(),
                        name: "file_read".into(),
                        input: json!({ "path": "a" }),
                    },
                    ContentBlock::ToolUse {
                        id: "missing_2".into(),
                        name: "file_read".into(),
                        input: json!({ "path": "b" }),
                    },
                ],
            },
            tool_result("ok_1", "成功配对结果"),
        ];

        let prepared = plugin
            .prepare_sync(make_input(history, Some(20_000)))
            .expect("清洗成功");

        assert_eq!(prepared.messages[0], user_msg("有效问题"));
        // 第一条助手消息保留了文本，剥离了无配对 ToolUse；孤立 stray_id 整条移除。
        assert_eq!(prepared.messages[1], asst_msg("保留合法文本"));
        // 第二条助手消息只保留已配对的 ok_1，剥离 missing_2。
        assert_eq!(prepared.messages.len(), 4);
        assert_eq!(prepared.messages[2].content.len(), 1);
        assert!(matches!(
            &prepared.messages[2].content[0],
            ContentBlock::ToolUse { id, .. } if id == "ok_1"
        ));
        assert_eq!(prepared.messages[3], tool_result("ok_1", "成功配对结果"));
    }

    #[test]
    fn level1_drops_oldest_complete_user_turns_preserving_order() {
        let plugin = ContextBudgetPlugin::default();
        let history = vec![
            user_msg(&"第一轮问题".repeat(30)),
            asst_msg(&"第一轮回复".repeat(30)),
            user_msg(&"第二轮问题".repeat(30)),
            asst_msg(&"第二轮回复".repeat(30)),
            user_msg("第三轮最新问题"),
        ];

        // 预算足以装下第 2 + 3 轮，装不下全部 3 轮。
        let t23_tokens = estimate_request_tokens(Some("保持简洁"), &[], &history[2..]);
        let all_tokens = estimate_request_tokens(Some("保持简洁"), &[], &history);
        assert!(all_tokens > t23_tokens);
        // 设定窗口 W 使 input_budget 落在 [t23_tokens, all_tokens - 1]（默认 25% 封顶 -> input = 75% W）。
        let target_window = (t23_tokens.saturating_mul(4) / 3).saturating_add(16);
        assert!(target_window * 3 / 4 < all_tokens);

        let prepared = plugin
            .prepare_sync(make_input(history.clone(), Some(target_window)))
            .expect("多轮裁剪成功");

        assert_eq!(prepared.system.as_deref(), Some("保持简洁"));
        assert_eq!(prepared.messages, history[2..].to_vec());
    }

    #[test]
    fn level2_pins_anchor_user_and_drops_oldest_atomic_parallel_tool_groups() {
        let plugin = ContextBudgetPlugin::default();
        // 单轮包含 2 组并行工具调用（每组 1 条 Assistant[2 ToolUse] + 2 条拆分 Tool 消息，第 2 组用纯 ToolResult User 消息验证兼容性）。
        let anchor = user_msg("请帮我分析仓库结构");
        let g1_asst = asst_tool_use(&["g1_a", "g1_b"]);
        let g1_res_a = tool_result("g1_a", &"旧结果甲".repeat(40));
        let g1_res_b = tool_result("g1_b", &"旧结果乙".repeat(40));

        let g2_asst = asst_tool_use(&["g2_a", "g2_b"]);
        let g2_res_a = Message {
            role: Role::User,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "g2_a".into(),
                content: vec![ToolResultContent::Text("最新结果甲".into())],
                is_error: false,
            }],
        };
        let g2_res_b = tool_result("g2_b", "最新结果乙");

        let history = vec![
            anchor.clone(),
            g1_asst,
            g1_res_a,
            g1_res_b,
            g2_asst.clone(),
            g2_res_a.clone(),
            g2_res_b.clone(),
        ];

        let expected_kept = vec![anchor.clone(), g2_asst, g2_res_a, g2_res_b];
        let kept_tokens = estimate_request_tokens(Some("保持简洁"), &[], &expected_kept);
        let all_tokens = estimate_request_tokens(Some("保持简洁"), &[], &history);
        let window = (kept_tokens.saturating_mul(4) / 3).saturating_add(20);
        assert!(window * 3 / 4 < all_tokens);

        let prepared = plugin
            .prepare_sync(make_input(history, Some(window)))
            .expect("末轮原子组裁剪成功");

        assert_eq!(prepared.messages, expected_kept);
    }

    #[test]
    fn stage4_truncates_oversized_tool_result_utf8_safely_with_cjk_and_emoji() {
        let plugin = ContextBudgetPlugin::default();
        let anchor = user_msg("读这个大文件");
        let asst = asst_tool_use(&["big_call"]);
        let big_text = "你好世界\u{1F680}\u{2728}代码片段".repeat(200);
        let res = tool_result("big_call", &big_text);
        let history = vec![anchor.clone(), asst.clone(), res];

        // 预算足以装下 anchor + asst + 截断后的 tool_result，但装不下完整 big_text。
        let prepared = plugin
            .prepare_sync(make_input(history, Some(400)))
            .expect("UTF-8 截断成功");

        assert_eq!(prepared.messages.len(), 3);
        assert_eq!(prepared.messages[0], anchor);
        assert_eq!(prepared.messages[1], asst);
        let ContentBlock::ToolResult { content, .. } = &prepared.messages[2].content[0] else {
            panic!("应保留 ToolResult");
        };
        let ToolResultContent::Text(truncated) = &content[0] else {
            panic!("应保留 ToolResult Text");
        };
        assert!(truncated.len() < big_text.len());
        assert!(
            truncated.ends_with(TRUNCATION_NOTICE)
                || truncated.ends_with(COMPACT_TRUNCATION_NOTICE)
        );
        let final_tokens = estimate_request_tokens(Some("保持简洁"), &[], &prepared.messages);
        assert!(
            final_tokens <= 300,
            "400 窗口 25% 预留后输入预算为 300，实际={final_tokens}"
        );
    }

    #[test]
    fn stage4_drops_latest_tool_group_if_still_over_and_never_empties_anchor_user() {
        let plugin = ContextBudgetPlugin::default();
        // 最新工具组含图片（1600 tokens），无法通过截断文本塞进 200 窗口（input_budget = 150）。
        let anchor = user_msg(&"超长中文用户提问\u{1F680}".repeat(80));
        let asst = asst_tool_use(&["img_call"]);
        let res = Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "img_call".into(),
                content: vec![ToolResultContent::Image(ImageSource::Url {
                    url: "https://example.com/huge.png".into(),
                })],
                is_error: false,
            }],
        };

        let prepared = plugin
            .prepare_sync(make_input(vec![anchor, asst, res], Some(200)))
            .expect("退回并截断 anchor_user");

        assert_eq!(prepared.messages.len(), 1);
        assert_eq!(prepared.messages[0].role, Role::User);
        let ContentBlock::Text { text } = &prepared.messages[0].content[0] else {
            panic!("应保留 User 文本");
        };
        assert!(!text.is_empty(), "严禁将唯一 User.Text 截成空串");

        // 极端极小窗口（W = 1 -> input_budget = 1）仍保底返回非空合法 User 消息，不抛错。
        let floor = plugin
            .prepare_sync(make_input(vec![user_msg("你好世界")], Some(1)))
            .expect("极小预算保底返回最小合法单元");
        assert_eq!(floor.messages.len(), 1);
        let ContentBlock::Text { text } = &floor.messages[0].content[0] else {
            panic!("应保留 User 文本");
        };
        assert!(!text.is_empty(), "极小窗口下也绝不可为空串");
    }

    #[test]
    fn preserves_thinking_opaque_when_within_budget() {
        let plugin = ContextBudgetPlugin::default();
        let opaque = ReasoningOpaque {
            protocol: ProtocolKind::AnthropicMessages,
            payload: "sig_abc".into(),
            item_id: None,
        };
        let history = vec![
            user_msg("你好"),
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Thinking {
                        text: "思考".into(),
                        opaque: Some(opaque.clone()),
                    },
                    ContentBlock::Text {
                        text: "回复".into(),
                    },
                ],
            },
        ];
        let prepared = plugin
            .prepare_sync(make_input(history.clone(), Some(20_000)))
            .expect("预算充足原样保留");
        assert_eq!(prepared.messages, history);
    }

    #[test]
    fn max_context_tokens_overrides_default_and_none_uses_config_default() {
        let small_default = ContextBudgetPlugin::new(ContextBudgetConfig {
            default_context_window: 300,
            ..ContextBudgetConfig::default()
        });
        let history = vec![
            user_msg(&"旧轮问题".repeat(40)),
            asst_msg(&"旧轮回复".repeat(40)),
            user_msg("最新短问题"),
        ];

        // None 使用插件默认 300 -> 裁剪旧轮。
        let by_default = small_default
            .prepare_sync(make_input(history.clone(), None))
            .expect("使用默认窗口裁剪成功");
        assert_eq!(by_default.messages, vec![user_msg("最新短问题")]);

        // Some(20_000) 覆盖插件默认 300 -> 完整保留。
        let by_override = small_default
            .prepare_sync(make_input(history.clone(), Some(20_000)))
            .expect("显式窗口覆盖默认成功");
        assert_eq!(by_override.messages, history);
    }

    #[test]
    fn strips_non_adjacent_duplicate_and_empty_id_tool_blocks() {
        let plugin = ContextBudgetPlugin::default();
        let history = vec![
            user_msg("开始"),
            // 中间被普通 User 隔开的 ToolUse / ToolResult 不可跨消息配对，须各自剥离。
            asst_tool_use(&["split_id"]),
            user_msg("插话"),
            tool_result("split_id", "迟到的孤立结果"),
            // 含空 ID 与重复 ID 的 ToolUse / ToolResult：仅保留首个合法配对。
            Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::ToolUse {
                        id: String::new(),
                        name: "file_read".into(),
                        input: json!({}),
                    },
                    ContentBlock::ToolUse {
                        id: "dup_id".into(),
                        name: "file_read".into(),
                        input: json!({ "a": 1 }),
                    },
                    ContentBlock::ToolUse {
                        id: "dup_id".into(),
                        name: "file_read".into(),
                        input: json!({ "a": 2 }),
                    },
                ],
            },
            tool_result("dup_id", "首次结果"),
            tool_result("dup_id", "重复结果"),
        ];

        let prepared = plugin
            .prepare_sync(make_input(history, Some(20_000)))
            .expect("清洗成功");

        assert_eq!(prepared.messages.len(), 4);
        assert_eq!(prepared.messages[0], user_msg("开始"));
        assert_eq!(prepared.messages[1], user_msg("插话"));
        assert_eq!(prepared.messages[2].content.len(), 1);
        assert!(matches!(
            &prepared.messages[2].content[0],
            ContentBlock::ToolUse { id, input, .. } if id == "dup_id" && input == &json!({ "a": 1 })
        ));
        assert_eq!(prepared.messages[3], tool_result("dup_id", "首次结果"));
    }

    #[test]
    fn water_filling_keeps_short_tool_result_intact_and_truncates_only_large_one() {
        let plugin = ContextBudgetPlugin::default();
        let anchor = user_msg("并行读取两个文件");
        let asst = asst_tool_use(&["short_call", "long_call"]);
        let short_res = tool_result("short_call", "ok");
        let long_res = tool_result("long_call", &"长输出内容\u{1F525}".repeat(200));

        let prepared = plugin
            .prepare_sync(make_input(
                vec![anchor, asst, short_res.clone(), long_res],
                Some(500),
            ))
            .expect("并行水平衡截断成功");

        assert_eq!(prepared.messages.len(), 4);
        // 短结果原样保留，未被误截断。
        assert_eq!(prepared.messages[2], short_res);
        // 长结果被截断并带合法提示后缀。
        let ContentBlock::ToolResult { content, .. } = &prepared.messages[3].content[0] else {
            panic!("应保留长结果 ToolResult");
        };
        let ToolResultContent::Text(truncated) = &content[0] else {
            panic!("应保留长结果 Text");
        };
        assert!(
            truncated.ends_with(TRUNCATION_NOTICE)
                || truncated.ends_with(COMPACT_TRUNCATION_NOTICE)
        );
        assert!(estimate_request_tokens(Some("保持简洁"), &[], &prepared.messages) <= 375);
    }

    #[test]
    fn tool_definitions_overhead_counts_against_budget() {
        let plugin = ContextBudgetPlugin::default();
        let heavy_tools = vec![ToolDefinition {
            name: "heavy_tool".into(),
            description: "复杂工具说明".repeat(40),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "payload": { "type": "string", "description": "参数说明".repeat(40) }
                }
            }),
            strict: Some(true),
        }];
        let history = vec![
            user_msg("第一轮问题"),
            asst_msg("第一轮回复"),
            user_msg("第二轮问题"),
        ];

        let with_tools_all = estimate_request_tokens(None, &heavy_tools, &history);
        let with_tools_last = estimate_request_tokens(None, &heavy_tools, &history[2..]);
        assert!(with_tools_all > with_tools_last);

        // 选取窗口使 input_budget 刚好能容纳 heavy_tools + 第 2 轮，但装不下 heavy_tools + 全部 2 轮。
        let window = (with_tools_last.saturating_mul(4) / 3).saturating_add(4);
        assert!(window * 3 / 4 < with_tools_all);

        let prepared = plugin
            .prepare_sync(ContextInput {
                session_id: "s1".into(),
                system: None,
                history,
                tools: heavy_tools,
                max_context_tokens: Some(window),
                max_output_tokens: None,
            })
            .expect("计入 tools 开销后裁剪成功");

        assert_eq!(prepared.messages, vec![user_msg("第二轮问题")]);
    }

    #[test]
    fn strips_empty_user_text_and_recognizes_image_only_user_anchor() {
        let plugin = ContextBudgetPlugin::default();

        // 前导空串 User("") + 后续 Assistant 碎片应一并清除，仅从有效 User("有效问题") 开始。
        let leading_empty = plugin
            .prepare_sync(make_input(
                vec![user_msg(""), asst_msg("前导助手碎片"), user_msg("有效问题")],
                Some(20_000),
            ))
            .expect("清理前导空 User 成功");
        assert_eq!(leading_empty.messages, vec![user_msg("有效问题")]);

        // 全空串 User("") 无有效内容时返回空 messages，防止发给 Anthropic 报 InvalidInput。
        let only_empty = plugin
            .prepare_sync(make_input(
                vec![user_msg(""), asst_msg("无主回复")],
                Some(20_000),
            ))
            .expect("全空 User 返回空列表");
        assert!(only_empty.messages.is_empty());

        // 纯图片 User 消息是合法锚点：清除前导碎片，并在超预算（150 < 1600）下保底保留不清空。
        let image_user = Message {
            role: Role::User,
            content: vec![ContentBlock::Image {
                source: ImageSource::Url {
                    url: "https://example.com/only-image.png".into(),
                },
            }],
        };
        let image_anchored = plugin
            .prepare_sync(make_input(
                vec![asst_msg("前导碎片"), image_user.clone()],
                Some(200),
            ))
            .expect("纯图片 User 锚点保底保留");
        assert_eq!(image_anchored.messages, vec![image_user]);
    }

    #[test]
    fn short_anchor_with_tool_result_image_drops_tool_group_leaving_anchor_untouched() {
        let plugin = ContextBudgetPlugin::default();
        // 短 anchor（~10 tokens）远小于 150 预算，但 ToolResultContent::Image 计 1_600 tokens，
        // 必须触发第 4 阶段整组丢弃工具交互并原样保留短 anchor_user。
        let short_anchor = user_msg("看图");
        let asst = asst_tool_use(&["img_only"]);
        let res = Message {
            role: Role::Tool,
            content: vec![ContentBlock::ToolResult {
                tool_use_id: "img_only".into(),
                content: vec![ToolResultContent::Image(ImageSource::Base64 {
                    media_type: "image/png".into(),
                    data: "AA==".into(),
                })],
                is_error: false,
            }],
        };

        let prepared = plugin
            .prepare_sync(make_input(vec![short_anchor.clone(), asst, res], Some(200)))
            .expect("超限图片工具组应整组丢弃");
        assert_eq!(prepared.messages, vec![short_anchor]);
    }

    #[test]
    fn tight_budget_uses_compact_truncation_notice_with_utf8_prefix() {
        let plugin = ContextBudgetPlugin::default();
        let anchor = user_msg("读");
        let asst = asst_tool_use(&["tight_call"]);
        let skeleton_res = tool_result("tight_call", "");
        let base =
            estimate_request_tokens(None, &[], &[anchor.clone(), asst.clone(), skeleton_res]);
        // 让 available_for_texts 精确落在 [7, 22]（取 15 tokens），命中 COMPACT_TRUNCATION_NOTICE 分支。
        // 无预留配置确保 input_budget == window == base + 15。
        let no_reserve_plugin = ContextBudgetPlugin::new(ContextBudgetConfig {
            default_context_window: 32_768,
            output_reserve_tokens: 0,
            safety_margin_tokens: 0,
            max_reserve_percent: 0,
        });
        let target_budget = base + 15;
        let prepared = no_reserve_plugin
            .prepare_sync(ContextInput {
                session_id: "s1".into(),
                system: None,
                history: vec![
                    anchor,
                    asst,
                    tool_result("tight_call", &"中文测试内容abcdefgh".repeat(20)),
                ],
                tools: Vec::new(),
                max_context_tokens: Some(target_budget),
                max_output_tokens: None,
            })
            .expect("紧凑截断分支成功");

        assert_eq!(prepared.messages.len(), 3);
        let ContentBlock::ToolResult { content, .. } = &prepared.messages[2].content[0] else {
            panic!("应保留 ToolResult");
        };
        let ToolResultContent::Text(truncated) = &content[0] else {
            panic!("应保留 ToolResult Text");
        };
        assert!(
            truncated.ends_with(COMPACT_TRUNCATION_NOTICE),
            "15 token 预算应精确命中紧凑截断后缀，实际={truncated:?}"
        );
        assert!(
            !truncated.ends_with(TRUNCATION_NOTICE),
            "15 token 预算不应使用标准长后缀"
        );
        assert!(
            truncated.len() > COMPACT_TRUNCATION_NOTICE.len(),
            "紧凑截断前应保留非空 UTF-8 前缀，实际={truncated:?}"
        );
        assert!(
            estimate_request_tokens(None, &[], &prepared.messages) <= target_budget,
            "紧凑截断后总估算须不超过预算"
        );
        // 确保默认插件在相同历史与大窗口下不受影响。
        let full = plugin
            .prepare_sync(make_input(
                vec![
                    user_msg("读"),
                    asst_tool_use(&["tight_call"]),
                    tool_result("tight_call", "短"),
                ],
                Some(20_000),
            ))
            .expect("大窗口正常通过");
        assert_eq!(full.messages.len(), 3);
    }

    #[test]
    fn max_output_tokens_overrides_default_reserve_and_none_uses_config_reserve() {
        let plugin = ContextBudgetPlugin::default();
        // 构造约 170_000 tokens 历史（介于 200_000 - 48_976 - 1_024 = 150_000 与 200_000 - 4_096 - 1_024 = 194_880 之间）。
        let chunk = "a".repeat(40_000); // 10_000 tokens
        let mut history = Vec::new();
        for idx in 0..8 {
            history.push(user_msg(&format!("U{idx}:{chunk}")));
            history.push(asst_msg(&format!("A{idx}:{chunk}")));
        }
        history.push(user_msg("最新问题"));

        let total_tokens = estimate_request_tokens(None, &[], &history);
        assert!(total_tokens > 150_000 && total_tokens <= 194_880);

        // max_output_tokens = None 时沿用 config.output_reserve_tokens（4096），170k 全部保留不裁剪。
        let kept_default = plugin
            .prepare_sync(ContextInput {
                session_id: "s1".into(),
                system: None,
                history: history.clone(),
                tools: Vec::new(),
                max_context_tokens: Some(200_000),
                max_output_tokens: None,
            })
            .expect("默认预留应成功");
        assert_eq!(kept_default.messages.len(), history.len());

        // max_output_tokens = Some(48_976) 时裁剪至 ≤ 200_000 - 48_976 - 1_024（150_000）。
        let trimmed = plugin
            .prepare_sync(ContextInput {
                session_id: "s1".into(),
                system: None,
                history,
                tools: Vec::new(),
                max_context_tokens: Some(200_000),
                max_output_tokens: Some(48_976),
            })
            .expect("显式输出预留裁剪应成功");
        assert!(trimmed.messages.len() < 17);
        let final_tokens = estimate_request_tokens(None, &[], &trimmed.messages);
        assert!(
            final_tokens <= 200_000 - 48_976 - 1_024,
            "裁剪后输入估算须 ≤ 150_000，实际={final_tokens}"
        );
    }
}
