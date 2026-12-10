//! 历史会话详情投影：纯文本回合聚合与步骤时间轴对齐（契约见 ADR-0011 第 6 节、ADR-0017 第 1 节）。
//!
//! 只读投影，绝不输出 `Role::Tool` 独立消息、`Thinking.opaque` 或 `RedactedThinking.opaque`；
//! 推理摘要、工具入出参与错误文本在出 Rust 前经 `security-redact` 统一脱敏；
//! 助手 `ContentBlock::Text`（`ChatMessageDto.content` 与 `TraceStepDto.text`）不经 `redact_text`，避免误伤示例代码。

use std::collections::HashMap;

use agent_core::{
    ContentBlock, Role, SessionRecord, StopReason, StoredMessage, ToolOutput, TraceEntry,
    TraceStepStatus, TraceToolStatus,
};

use crate::dto::{
    ChatMessageDto, ChatMessageRoleDto, RunFinishedOutcomeDto, SessionDetailDto, SessionSummaryDto,
    StopReasonDto, TokenUsageDto, ToolCallStatusDto, ToolOutputDto, TraceStepDto,
    TraceStepStatusDto, TraceToolCallDto,
};

/// 以 `Role::User` 划分的一个逻辑回合；`user == None` 为首条 User 之前的虚拟前置区间。
struct Turn<'a> {
    user: Option<&'a StoredMessage>,
    rest: Vec<&'a StoredMessage>,
    traces: Vec<&'a TraceEntry>,
}

/// 将会话记录、完整 IR 历史与 Trace 投影为安全的 `SessionDetailDto`。
///
/// - 按 `seq ASC` 排列的 `Role::User` 划分回合 `[user_seq_i, user_seq_{i+1})`；
/// - `assistant` 正文仅拼接回合内 `Role::Assistant` 的非空 `Text` 块（`"\n\n"` 连接，与实时 `text_delta` 一致）；
/// - Trace 按 `turn_seq` 归入锚定 User 所在回合（找不到精确锚点时归入其前最近的回合），
///   回合内按各 `run_id` 首次出现时间、步内 `step_index` 排序后与 `Assistant` 消息顺序对齐。
#[must_use]
pub fn project_session_detail(
    session: SessionRecord,
    stored_messages: &[StoredMessage],
    traces: &[TraceEntry],
    is_active: bool,
) -> SessionDetailDto {
    let mut sorted: Vec<&StoredMessage> = stored_messages.iter().collect();
    sorted.sort_by(|a, b| {
        a.seq
            .cmp(&b.seq)
            .then(a.created_at_ms.cmp(&b.created_at_ms))
            .then(a.id.cmp(&b.id))
    });

    let mut turns = vec![Turn {
        user: None,
        rest: Vec::new(),
        traces: Vec::new(),
    }];
    for stored in sorted {
        if stored.message.role == Role::User {
            turns.push(Turn {
                user: Some(stored),
                rest: Vec::new(),
                traces: Vec::new(),
            });
        } else if let Some(last) = turns.last_mut() {
            last.rest.push(stored);
        }
    }

    for trace in traces {
        let index = turns
            .iter()
            .rposition(|turn| turn.user.is_some_and(|user| user.seq <= trace.turn_seq))
            .unwrap_or(0);
        turns[index].traces.push(trace);
    }

    let mut projected = Vec::new();
    let last_turn = turns.len().saturating_sub(1);
    for (index, mut turn) in turns.into_iter().enumerate() {
        // 运行中的会话，末回合可能只是下一步尚未开始，不能据最后一条 Trace 推断终态。
        let in_progress = is_active && index == last_turn;
        if let Some(user) = turn.user {
            let mut parts = Vec::new();
            extract_non_empty_text_blocks(&user.message.content, &mut parts);
            projected.push(ChatMessageDto {
                id: user.id.clone(),
                role: ChatMessageRoleDto::User,
                content: parts.join("\n\n"),
                created_at_ms: user.created_at_ms,
                status: None,
                usage: None,
                steps: Vec::new(),
            });
        }
        order_turn_traces(&mut turn.traces);
        if let Some(assistant) = project_assistant_turn(&turn.rest, &turn.traces, in_progress) {
            projected.push(assistant);
        }
    }

    SessionDetailDto {
        session: SessionSummaryDto::from_record(session, is_active),
        messages: projected,
        is_active,
    }
}

/// 同一回合可能含多次运行（如空入参重试）：按运行首次出现时间分组，组内按 `step_index` 排列。
fn order_turn_traces(traces: &mut [&TraceEntry]) {
    let mut run_rank: HashMap<&str, (i64, usize)> = HashMap::new();
    for (position, trace) in traces.iter().enumerate() {
        run_rank
            .entry(trace.run_id.as_str())
            .and_modify(|rank| rank.0 = rank.0.min(trace.created_at_ms))
            .or_insert((trace.created_at_ms, position));
    }
    traces.sort_by(|a, b| {
        let rank_a = run_rank.get(a.run_id.as_str()).copied().unwrap_or_default();
        let rank_b = run_rank.get(b.run_id.as_str()).copied().unwrap_or_default();
        rank_a
            .cmp(&rank_b)
            .then(a.step_index.cmp(&b.step_index))
            .then(a.created_at_ms.cmp(&b.created_at_ms))
            .then(a.id.cmp(&b.id))
    });
}

/// 回合终态取最后一条 Trace：Failed/Cancelled 直接映射（步间取消由内核补写边界 Trace）；
/// 最后一步 Completed、停在 `ToolUse` 且确实执行过工具，说明本该继续却没有下一步，只可能是步数上限。
/// `ToolUse` 但无工具块的响应内核按正常完成收尾，不能据此推断。
fn turn_outcome(traces: &[&TraceEntry], in_progress: bool) -> RunFinishedOutcomeDto {
    match traces.last() {
        Some(trace) if trace.status == TraceStepStatus::Failed => RunFinishedOutcomeDto::Failed,
        Some(trace) if trace.status == TraceStepStatus::Cancelled => {
            RunFinishedOutcomeDto::Cancelled
        }
        Some(trace)
            if !in_progress
                && trace.stop_reason == Some(StopReason::ToolUse)
                && !trace.tool_calls.is_empty() =>
        {
            RunFinishedOutcomeDto::MaxStepsExceeded
        }
        _ => RunFinishedOutcomeDto::Completed,
    }
}

/// 步间取消的边界 Trace：内核在下一步开始前写入，不带模型、响应与工具。实时流在该检查点
/// 不发 `step_started`，所以它只参与回合终态判定，不投影为步骤，保持实时与历史步数一致。
/// 进入步后的取消 Trace 由 `StepTrace::new` 带上模型名，不会被误判。
fn is_step_boundary_marker(trace: &TraceEntry) -> bool {
    trace.status == TraceStepStatus::Cancelled
        && trace.model.is_none()
        && trace.stop_reason.is_none()
        && trace.tool_calls.is_empty()
}

fn project_assistant_turn(
    bucket: &[&StoredMessage],
    traces: &[&TraceEntry],
    in_progress: bool,
) -> Option<ChatMessageDto> {
    let assistants: Vec<&StoredMessage> = bucket
        .iter()
        .copied()
        .filter(|stored| stored.message.role == Role::Assistant)
        .collect();
    let mut parts = Vec::new();
    for stored in &assistants {
        extract_non_empty_text_blocks(&stored.message.content, &mut parts);
    }
    let tool_results = collect_tool_results(bucket);
    let visible: Vec<&TraceEntry> = traces
        .iter()
        .copied()
        .filter(|trace| !is_step_boundary_marker(trace))
        .collect();
    let steps = align_steps(&assistants, &visible, &tool_results);
    if parts.is_empty() && steps.is_empty() {
        return None;
    }

    let id = assistants
        .first()
        .map(|stored| stored.id.clone())
        .or_else(|| visible.first().map(|trace| trace.id.clone()))
        .or_else(|| steps.first().map(|step| step.id.clone()))?;
    let created_at_ms = traces
        .last()
        .map(|trace| trace.created_at_ms)
        .or_else(|| assistants.last().map(|stored| stored.created_at_ms))?;
    let status = turn_outcome(traces, in_progress);
    let usage = (!visible.is_empty()).then(|| {
        visible.iter().fold(TokenUsageDto::default(), |acc, trace| {
            add_usage(acc, TokenUsageDto::from(trace.usage))
        })
    });

    Some(ChatMessageDto {
        id,
        role: ChatMessageRoleDto::Assistant,
        content: parts.join("\n\n"),
        created_at_ms,
        status: Some(status),
        usage,
        steps,
    })
}

/// 顺序对齐 Trace 与 `Assistant` 消息：
/// - 无模型响应的 Trace（`stop_reason == None`，如模型流中途失败）不消费消息；
/// - 含工具的 Trace 只与包含其首个 `tool_use_id` 的消息配对，避免“首个工具即失败、消息未落盘”
///   的 Trace 错配到下一次重试的消息；
/// - 未被配对的尾部消息按 ADR-0017 第 1 节合成只读兜底步骤：含推理或工具块时合成，
///   当 `steps` 已非空时尾部纯正文消息亦合成兜底步骤承载 `text`；单条纯文本且无 Trace 时不合成步骤。
fn align_steps(
    assistants: &[&StoredMessage],
    traces: &[&TraceEntry],
    tool_results: &HashMap<&str, ToolOutput>,
) -> Vec<TraceStepDto> {
    let mut steps = Vec::with_capacity(traces.len().max(assistants.len()));
    let mut cursor = 0;
    for trace in traces {
        let paired = match assistants.get(cursor) {
            Some(message) if trace.stop_reason.is_some() && trace_matches(trace, message) => {
                cursor += 1;
                Some(*message)
            }
            _ => None,
        };
        steps.push(step_from_trace(trace, paired));
    }
    for message in assistants.iter().skip(cursor) {
        if let Some(step) = fallback_step(message, tool_results, steps.len(), !steps.is_empty()) {
            steps.push(step);
        }
    }
    steps
}

fn trace_matches(trace: &TraceEntry, message: &StoredMessage) -> bool {
    trace.tool_calls.first().is_none_or(|call| {
        message.message.content.iter().any(
            |block| matches!(block, ContentBlock::ToolUse { id, .. } if *id == call.tool_use_id),
        )
    })
}

fn step_from_trace(trace: &TraceEntry, message: Option<&StoredMessage>) -> TraceStepDto {
    let (thinking_text, has_redacted) = message.map_or((None, false), reasoning_summary);
    let text = message.and_then(step_text);
    TraceStepDto {
        id: trace.id.clone(),
        step_index: trace.step_index,
        model: trace.model.clone(),
        duration_ms: Some(trace.duration_ms),
        first_token_ms: trace.first_token_ms,
        model_duration_ms: trace.model_duration_ms,
        stop_reason: trace.stop_reason.as_ref().map(StopReasonDto::from),
        usage: Some(TokenUsageDto::from(trace.usage)),
        thinking_text,
        has_redacted_thinking: has_redacted.then_some(true),
        text,
        tool_calls: trace
            .tool_calls
            .iter()
            .map(|call| TraceToolCallDto {
                tool_use_id: call.tool_use_id.clone(),
                tool_name: call.tool_name.clone(),
                arguments: security_redact::redact_json_value(&call.arguments),
                output: Some(ToolOutputDto::redacted(&call.output)),
                duration_ms: Some(call.duration_ms),
                status: match call.status {
                    TraceToolStatus::Completed => ToolCallStatusDto::Completed,
                    TraceToolStatus::Error => ToolCallStatusDto::Error,
                    TraceToolStatus::Cancelled => ToolCallStatusDto::Cancelled,
                },
            })
            .collect(),
        error: trace.error.as_deref().map(security_redact::redact_text),
        status: match trace.status {
            TraceStepStatus::Completed => TraceStepStatusDto::Completed,
            TraceStepStatus::Cancelled => TraceStepStatusDto::Cancelled,
            TraceStepStatus::Failed => TraceStepStatusDto::Failed,
        },
    }
}

fn fallback_step(
    message: &StoredMessage,
    tool_results: &HashMap<&str, ToolOutput>,
    position: usize,
    allow_text_only: bool,
) -> Option<TraceStepDto> {
    let (thinking_text, has_redacted) = reasoning_summary(message);
    let text = step_text(message);
    let tool_calls: Vec<TraceToolCallDto> = message
        .message
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, name, input } => {
                let output = tool_results.get(id.as_str());
                Some(TraceToolCallDto {
                    tool_use_id: id.clone(),
                    tool_name: name.clone(),
                    arguments: security_redact::redact_json_value(input),
                    output: output.map(ToolOutputDto::redacted),
                    duration_ms: None,
                    status: tool_status(output.is_some_and(|out| out.is_error)),
                })
            }
            _ => None,
        })
        .collect();
    let has_structural = thinking_text.is_some() || has_redacted || !tool_calls.is_empty();
    if !has_structural && !(allow_text_only && text.is_some()) {
        return None;
    }
    Some(TraceStepDto {
        id: format!("{}:step", message.id),
        step_index: u32::try_from(position).unwrap_or(u32::MAX),
        model: None,
        duration_ms: None,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: None,
        usage: None,
        thinking_text,
        has_redacted_thinking: has_redacted.then_some(true),
        text,
        tool_calls,
        error: None,
        status: TraceStepStatusDto::Completed,
    })
}

/// 提取单步助手非空 `ContentBlock::Text` 块并按块序以 `"\n\n"` 拼接；
/// 全空时返回 `None`，绝不产出 `Some("")`。不经 `redact_text`，避免误伤示例代码（ADR-0017 第 1 节）。
fn step_text(message: &StoredMessage) -> Option<String> {
    let mut parts = Vec::new();
    extract_non_empty_text_blocks(&message.message.content, &mut parts);
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// 抽取只读推理摘要：`Thinking.text` 脱敏后拼接，`RedactedThinking` 仅置标志位，两者的 `opaque` 一律丢弃。
fn reasoning_summary(message: &StoredMessage) -> (Option<String>, bool) {
    let mut texts = Vec::new();
    let mut has_redacted = false;
    for block in &message.message.content {
        match block {
            ContentBlock::Thinking { text, .. } if !text.is_empty() => {
                texts.push(security_redact::redact_text(text));
            }
            ContentBlock::RedactedThinking { .. } => has_redacted = true,
            _ => {}
        }
    }
    let thinking_text = (!texts.is_empty()).then(|| texts.join("\n\n"));
    (thinking_text, has_redacted)
}

fn collect_tool_results<'a>(bucket: &[&'a StoredMessage]) -> HashMap<&'a str, ToolOutput> {
    let mut results = HashMap::new();
    for stored in bucket {
        if stored.message.role != Role::Tool {
            continue;
        }
        for block in &stored.message.content {
            if let ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } = block
            {
                results.insert(
                    tool_use_id.as_str(),
                    ToolOutput {
                        content: content.clone(),
                        is_error: *is_error,
                    },
                );
            }
        }
    }
    results
}

/// 兜底步骤（无 Trace 配对）的工具状态：只按 `ToolResult.is_error` 取值，不从出参文案推断 `cancelled`。
const fn tool_status(is_error: bool) -> ToolCallStatusDto {
    if is_error {
        ToolCallStatusDto::Error
    } else {
        ToolCallStatusDto::Completed
    }
}

/// 提取消息内非空 `ContentBlock::Text` 块，显式丢弃推理、工具与图片载荷。
fn extract_non_empty_text_blocks(blocks: &[ContentBlock], out: &mut Vec<String>) {
    for block in blocks {
        if let ContentBlock::Text { text } = block
            && !text.is_empty()
        {
            out.push(text.clone());
        }
    }
}

fn add_usage(lhs: TokenUsageDto, rhs: TokenUsageDto) -> TokenUsageDto {
    TokenUsageDto {
        input_tokens: lhs.input_tokens.saturating_add(rhs.input_tokens),
        output_tokens: lhs.output_tokens.saturating_add(rhs.output_tokens),
        cache_read_tokens: add_opt(lhs.cache_read_tokens, rhs.cache_read_tokens),
        cache_creation_tokens: add_opt(lhs.cache_creation_tokens, rhs.cache_creation_tokens),
        reasoning_tokens: add_opt(lhs.reasoning_tokens, rhs.reasoning_tokens),
        total_tokens: add_opt(lhs.total_tokens, rhs.total_tokens),
    }
}

fn add_opt(lhs: Option<u64>, rhs: Option<u64>) -> Option<u64> {
    match (lhs, rhs) {
        (Some(a), Some(b)) => Some(a.saturating_add(b)),
        (one, None) | (None, one) => one,
    }
}
