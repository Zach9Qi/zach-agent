//! 历史会话详情投影：纯文本回合聚合与步骤时间轴对齐（契约见 ADR-0011 第 6 节、ADR-0017 第 1 节）。
//!
//! 只读投影，绝不输出 `Role::Tool` 独立消息、`Thinking.opaque` 或 `RedactedThinking.opaque`；
//! 推理摘要、工具入出参与错误文本在出 Rust 前经 `security-redact` 统一脱敏；
//! 助手 `ContentBlock::Text`（`ChatMessageDto.content` 与 `TraceStepDto.text`）不经 `redact_text`，避免误伤示例代码。

use std::collections::HashMap;

use agent_core::{
    AttachmentOrigin, CompactionRecord, ContentBlock, Role, RunOutcome, SessionAttachmentRecord,
    SessionRecord, StopReason, StoredMessage, ToolOutput, TraceEntry, TraceStepStatus,
    TraceToolStatus, TurnOutcomeRecord,
};

use crate::dto::{
    ChatMessageDto, ChatMessageRoleDto, ContextStatusDto, RunFinishedOutcomeDto,
    SessionAttachmentDto, SessionCompactionDto, SessionCostSummaryDto, SessionDetailDto,
    SessionSummaryDto, StopReasonDto, TokenUsageDto, ToolCallStatusDto, ToolOutputDto,
    TraceStepDto, TraceStepStatusDto, TraceToolCallDto,
};

/// 以 `Role::User` 划分的一个逻辑回合；`user == None` 为首条 User 之前的虚拟前置区间。
struct Turn<'a> {
    user: Option<&'a StoredMessage>,
    rest: Vec<&'a StoredMessage>,
    traces: Vec<&'a TraceEntry>,
    outcome: Option<&'a TurnOutcomeRecord>,
}

/// 将会话记录、完整 IR 历史、Trace 与显式回合终态记录投影为安全的 `SessionDetailDto`。
///
/// - 按 `seq ASC` 排列的 `Role::User` 划分回合 `[user_seq_i, user_seq_{i+1})`；
/// - `assistant` 正文仅拼接回合内 `Role::Assistant` 的非空 `Text` 块（`"\n\n"` 连接，与实时 `text_delta` 一致）；
/// - Trace 与 `TurnOutcomeRecord` 均按 `turn_seq` 归入锚定 User 所在回合（找不到精确锚点时归入其前最近的回合）；
///   已结束回合终态与 `created_at_ms` 优先取显式 `TurnOutcomeRecord`（缺失时回退末条 `TraceEntry`）；
///   运行中末回合的 `status` 恒为 `None`，`created_at_ms` 取末条 `TraceEntry` 或助手消息时间。
#[must_use]
pub fn project_session_detail(
    session: SessionRecord,
    stored_messages: &[StoredMessage],
    traces: &[TraceEntry],
    turn_outcomes: &[TurnOutcomeRecord],
    is_active: bool,
) -> SessionDetailDto {
    project_session_detail_with_context(
        session,
        stored_messages,
        traces,
        turn_outcomes,
        &[],
        None,
        is_active,
    )
}

/// 同 [`project_session_detail`]，同时注入持久化压缩检查点列表与实时上下文水位状态（ADR-0025 第 5 节）。
#[must_use]
pub fn project_session_detail_with_context(
    session: SessionRecord,
    stored_messages: &[StoredMessage],
    traces: &[TraceEntry],
    turn_outcomes: &[TurnOutcomeRecord],
    compactions: &[CompactionRecord],
    context_status: Option<ContextStatusDto>,
    is_active: bool,
) -> SessionDetailDto {
    project_session_detail_with_attachments(
        session,
        stored_messages,
        traces,
        turn_outcomes,
        compactions,
        context_status,
        &[],
        is_active,
    )
}

/// 同 [`project_session_detail_with_context`]，同时注入会话附件元数据并仅向消息投影非回注附件（ADR-0030）。
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn project_session_detail_with_attachments(
    session: SessionRecord,
    stored_messages: &[StoredMessage],
    traces: &[TraceEntry],
    turn_outcomes: &[TurnOutcomeRecord],
    compactions: &[CompactionRecord],
    context_status: Option<ContextStatusDto>,
    attachments: &[SessionAttachmentRecord],
    is_active: bool,
) -> SessionDetailDto {
    let attachments_by_id: HashMap<&str, &SessionAttachmentRecord> = attachments
        .iter()
        .filter(|att| att.origin == AttachmentOrigin::User)
        .map(|att| (att.id.as_str(), att))
        .collect();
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
        outcome: None,
    }];
    for stored in sorted {
        if stored.message.role == Role::User {
            turns.push(Turn {
                user: Some(stored),
                rest: Vec::new(),
                traces: Vec::new(),
                outcome: None,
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

    for record in turn_outcomes {
        let index = turns
            .iter()
            .rposition(|turn| turn.user.is_some_and(|user| user.seq <= record.turn_seq))
            .unwrap_or(0);
        let replace = turns[index].outcome.is_none_or(|existing| {
            (record.turn_seq, record.finished_at_ms) >= (existing.turn_seq, existing.finished_at_ms)
        });
        if replace {
            turns[index].outcome = Some(record);
        }
    }

    let mut projected = Vec::new();
    let last_turn = turns.len().saturating_sub(1);
    for (index, mut turn) in turns.into_iter().enumerate() {
        // 运行中的会话，末回合可能只是下一步尚未开始（或空入参重试中），不能据旧终态或末条 Trace 推断终态。
        let in_progress = is_active && index == last_turn;
        if let Some(user) = turn.user {
            let mut parts = Vec::new();
            extract_non_empty_text_blocks(&user.message.content, &mut parts);
            let msg_attachments: Vec<SessionAttachmentDto> = user
                .message
                .content
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::ImageRef {
                        attachment_id,
                        seq_no,
                        filename,
                        media_type,
                        byte_size,
                        width,
                        height,
                        reattached: false,
                    } => Some(
                        attachments_by_id
                            .get(attachment_id.as_str())
                            .map(|rec| SessionAttachmentDto::from(*rec))
                            .unwrap_or_else(|| SessionAttachmentDto {
                                id: attachment_id.clone(),
                                seq_no: *seq_no,
                                message_seq: user.seq,
                                filename: filename.clone(),
                                media_type: media_type.clone(),
                                byte_size: *byte_size,
                                width: *width,
                                height: *height,
                                created_at_ms: user.created_at_ms,
                            }),
                    ),
                    _ => None,
                })
                .collect();
            projected.push(ChatMessageDto {
                id: user.id.clone(),
                role: ChatMessageRoleDto::User,
                content: parts.join("\n\n"),
                created_at_ms: user.created_at_ms,
                status: None,
                usage: None,
                steps: Vec::new(),
                attachments: msg_attachments,
            });
        }
        order_turn_traces(&mut turn.traces);
        if let Some(assistant) =
            project_assistant_turn(&turn.rest, &turn.traces, turn.outcome, in_progress)
        {
            projected.push(assistant);
        }
    }

    let projected_compactions = compactions
        .iter()
        .map(SessionCompactionDto::from_record)
        .collect();
    let cost_summary = compute_session_cost_summary(traces, compactions);
    let total_cost_micro_usd = cost_summary.map(|summary| summary.total_micro_usd);

    SessionDetailDto {
        session: SessionSummaryDto::from_record_with_cost(session, is_active, total_cost_micro_usd),
        messages: projected,
        is_active,
        compactions: projected_compactions,
        context_status,
        cost_summary,
    }
}

fn trace_consumed_model_usage(trace: &TraceEntry) -> bool {
    trace.stop_reason.is_some()
        || trace.usage.input_tokens > 0
        || trace.usage.output_tokens > 0
        || trace.usage.cache_read_tokens.unwrap_or(0) > 0
        || trace.usage.cache_creation_tokens.unwrap_or(0) > 0
        || trace.usage.reasoning_tokens.unwrap_or(0) > 0
        || trace.usage.total_tokens.unwrap_or(0) > 0
}

fn compute_session_cost_summary(
    traces: &[TraceEntry],
    compactions: &[CompactionRecord],
) -> Option<SessionCostSummaryDto> {
    let mut total_micro_usd: u64 = 0;
    let mut priced_steps: u32 = 0;
    let mut unpriced_steps: u32 = 0;
    let mut priced_compactions: u32 = 0;
    let mut unpriced_compactions: u32 = 0;

    for trace in traces {
        if let Some(cost) = trace.cost_micro_usd {
            total_micro_usd = total_micro_usd.saturating_add(cost);
            priced_steps = priced_steps.saturating_add(1);
        } else if trace_consumed_model_usage(trace) {
            unpriced_steps = unpriced_steps.saturating_add(1);
        }
    }

    for record in compactions {
        if let Some(cost) = record.details.cost_micro_usd {
            total_micro_usd = total_micro_usd.saturating_add(cost);
            priced_compactions = priced_compactions.saturating_add(1);
        } else if record.details.usage.is_some() {
            unpriced_compactions = unpriced_compactions.saturating_add(1);
        }
    }

    (priced_steps > 0 || priced_compactions > 0).then_some(SessionCostSummaryDto {
        total_micro_usd,
        priced_steps,
        unpriced_steps,
        priced_compactions,
        unpriced_compactions,
    })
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

const fn outcome_to_dto(outcome: &RunOutcome) -> RunFinishedOutcomeDto {
    match outcome {
        RunOutcome::Completed => RunFinishedOutcomeDto::Completed,
        RunOutcome::Cancelled => RunFinishedOutcomeDto::Cancelled,
        RunOutcome::MaxStepsExceeded => RunFinishedOutcomeDto::MaxStepsExceeded,
        RunOutcome::Failed { .. } => RunFinishedOutcomeDto::Failed,
    }
}

/// 缺失显式 `TurnOutcomeRecord` 时的已结束回合兜底终态判定：取末条 Trace 的状态；
/// 若末步 Completed、停在 `ToolUse` 且确实执行过工具，则推断为步数上限。
fn turn_outcome_from_traces(traces: &[&TraceEntry]) -> RunFinishedOutcomeDto {
    match traces.last() {
        Some(trace) if trace.status == TraceStepStatus::Failed => RunFinishedOutcomeDto::Failed,
        Some(trace) if trace.status == TraceStepStatus::Cancelled => {
            RunFinishedOutcomeDto::Cancelled
        }
        Some(trace)
            if trace.stop_reason == Some(StopReason::ToolUse) && !trace.tool_calls.is_empty() =>
        {
            RunFinishedOutcomeDto::MaxStepsExceeded
        }
        _ => RunFinishedOutcomeDto::Completed,
    }
}

/// 判定显式 `TurnOutcomeRecord` 是否对当前已结束回合有效：
/// 若已存在更晚一次运行（不同 `run_id`）写入的轨迹且该记录的 `run_id` 属于更早运行
/// （续跑末次尽力写 `turn_outcomes` 失败导致旧记录残留），则回退至末条 Trace。
fn effective_turn_outcome<'a>(
    traces: &[&TraceEntry],
    outcome: Option<&'a TurnOutcomeRecord>,
) -> Option<&'a TurnOutcomeRecord> {
    let record = outcome?;
    let superseded_by_newer_run = traces.last().is_some_and(|last| {
        !last.run_id.is_empty()
            && last.run_id != record.run_id
            && (traces.iter().any(|trace| trace.run_id == record.run_id)
                || record.finished_at_ms < last.created_at_ms)
    });
    (!superseded_by_newer_run).then_some(record)
}

fn project_assistant_turn(
    bucket: &[&StoredMessage],
    traces: &[&TraceEntry],
    outcome: Option<&TurnOutcomeRecord>,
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
    let steps = align_steps(&assistants, traces, &tool_results);
    // 严格保留空轮不捏造气泡契约：首步前取消即使已写 TurnOutcomeRecord，0 正文且 0 步骤仍返回 None。
    if parts.is_empty() && steps.is_empty() {
        return None;
    }

    let id = assistants
        .first()
        .map(|stored| stored.id.clone())
        .or_else(|| traces.first().map(|trace| trace.id.clone()))
        .or_else(|| steps.first().map(|step| step.id.clone()))?;
    let effective = (!in_progress)
        .then(|| effective_turn_outcome(traces, outcome))
        .flatten();
    let created_at_ms = effective
        .map(|record| record.finished_at_ms)
        .or_else(|| traces.last().map(|trace| trace.created_at_ms))
        .or_else(|| assistants.last().map(|stored| stored.created_at_ms))?;
    let status = (!in_progress).then(|| {
        effective.map_or_else(
            || turn_outcome_from_traces(traces),
            |record| outcome_to_dto(&record.outcome),
        )
    });
    let usage = (!traces.is_empty()).then(|| {
        traces.iter().fold(TokenUsageDto::default(), |acc, trace| {
            add_usage(acc, TokenUsageDto::from(trace.usage))
        })
    });

    Some(ChatMessageDto {
        id,
        role: ChatMessageRoleDto::Assistant,
        content: parts.join("\n\n"),
        created_at_ms,
        status,
        usage,
        steps,
        attachments: Vec::new(),
    })
}

/// 顺序对齐 Trace 与 `Assistant` 消息：
/// - 无模型响应的 Trace（`stop_reason == None`，如模型流中途失败）不消费消息；
/// - 处于 Path 2 未持久化分支的 `StopReason::ContextWindowExceeded`（`context_through_seq == None`）不消费消息，
///   防止抢占下一步恢复答复的助手消息；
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
        let can_pair_assistant = trace.stop_reason.is_some()
            && !(trace.stop_reason == Some(StopReason::ContextWindowExceeded)
                && trace.context_through_seq.is_none());
        let paired = match assistants.get(cursor) {
            Some(message) if can_pair_assistant && trace_matches(trace, message) => {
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
        cost_micro_usd: trace.cost_micro_usd,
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
        cost_micro_usd: None,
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
                        display_text: None,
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
