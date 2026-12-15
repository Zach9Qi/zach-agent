//! 内核 `AgentEvent` 到前端 `ChatStreamEvent` 的脱敏投影函数。

use agent_core::{
    AgentEvent, ApprovalRequest, ModelStreamEvent, StreamBlockDelta, StreamBlockKind,
};

use super::super::approval::RememberOption;
use super::super::common::non_blank_model;
use super::super::compaction::{CompactionTriggerKindDto, ContextStatusDto, SessionCompactionDto};
use super::super::session::TokenUsageDto;
use super::super::trace::{StopReasonDto, ToolOutputDto};
use super::{
    ChatStreamEvent, ProviderRecoveryActionDto, RetryResolutionDto, project_message_start_usage,
    project_partial_usage,
};

fn project_model_stream_event(
    step_index: u32,
    event: &ModelStreamEvent,
) -> Option<ChatStreamEvent> {
    match event {
        ModelStreamEvent::MessageStart { model, usage, .. } => {
            let model = non_blank_model(model.as_deref());
            let usage = usage.as_ref().and_then(project_message_start_usage);
            if model.is_none() && usage.is_none() {
                None
            } else {
                Some(ChatStreamEvent::ModelProgress {
                    step_index,
                    model,
                    first_token_ms: None,
                    usage,
                })
            }
        }
        ModelStreamEvent::MessageDelta {
            usage: Some(usage), ..
        } => project_partial_usage(usage).map(|partial| ChatStreamEvent::ModelProgress {
            step_index,
            model: None,
            first_token_ms: None,
            usage: Some(partial),
        }),
        ModelStreamEvent::BlockDelta {
            index,
            delta: StreamBlockDelta::Text(text),
        } => Some(ChatStreamEvent::TextDelta {
            step_index,
            block_index: *index,
            delta: text.clone(),
        }),
        ModelStreamEvent::BlockDelta {
            index,
            delta: StreamBlockDelta::Thinking(text),
        } => Some(ChatStreamEvent::ThinkingDelta {
            step_index,
            block_index: *index,
            delta: text.clone(),
        }),
        ModelStreamEvent::BlockStart {
            index,
            kind: StreamBlockKind::RedactedThinking { .. },
        } => Some(ChatStreamEvent::RedactedThinking {
            step_index,
            block_index: *index,
        }),
        _ => None,
    }
}

fn project_retry_event(event: &AgentEvent) -> Option<ChatStreamEvent> {
    match event {
        AgentEvent::StepAttemptFailed {
            step_index,
            attempt_index,
            model,
            recovery,
            error_code,
            error_message,
            retry_after_ms,
            had_partial_output,
            duration_ms,
            first_token_ms,
            ..
        } => Some(ChatStreamEvent::StepAttemptFailed {
            step_index: *step_index,
            attempt_index: *attempt_index,
            model: model.clone(),
            recovery: ProviderRecoveryActionDto::from(*recovery),
            error_code: error_code.as_deref().map(security_redact::redact_text),
            error_message: security_redact::redact_text(error_message),
            retry_after_ms: *retry_after_ms,
            had_partial_output: *had_partial_output,
            duration_ms: *duration_ms,
            first_token_ms: *first_token_ms,
        }),
        AgentEvent::StepRetryScheduled {
            step_index,
            attempt_index,
            max_attempts,
            delay_ms,
            reason,
            recovery,
            reset_draft,
            ..
        } => Some(ChatStreamEvent::StepRetryScheduled {
            step_index: *step_index,
            attempt_index: *attempt_index,
            max_attempts: *max_attempts,
            delay_ms: *delay_ms,
            reason: security_redact::redact_text(reason),
            recovery: ProviderRecoveryActionDto::from(*recovery),
            reset_draft: *reset_draft,
        }),
        AgentEvent::StepRetryResolved {
            step_index,
            attempt_index,
            resolution,
            ..
        } => Some(ChatStreamEvent::StepRetryResolved {
            step_index: *step_index,
            attempt_index: *attempt_index,
            resolution: RetryResolutionDto::from(*resolution),
        }),
        _ => None,
    }
}

fn project_approval_requested(request: &ApprovalRequest) -> ChatStreamEvent {
    ChatStreamEvent::ApprovalRequested {
        step_index: request.step_index,
        tool_use_id: request.prompt.tool_use_id.clone(),
        tool_name: request.prompt.tool_name.clone(),
        arguments: security_redact::redact_json_value(&request.arguments),
        reason: security_redact::redact_text(&request.prompt.reason),
        remember_options: request
            .prompt
            .remember_options
            .iter()
            .map(|opt| RememberOption {
                option_id: opt.option_id.clone(),
                label: security_redact::redact_text(&opt.label),
                payload: opt.payload.clone(),
            })
            .collect(),
    }
}

/// 将内核 `AgentEvent` 投影为可安全下发前端的 `ChatStreamEvent`。
///
/// 显式过滤与脱敏：
/// - `AgentEvent::RunFinished`：由后台任务在释放 `RunRegistry` 锁后统一构造并发送唯一终态；
/// - `ThinkingOpaque`：包含协议签名/密文，严禁出 Rust；
/// - `AgentEvent::ModelCompleted`：仅投影标量观测字段为 `ChatStreamEvent::ModelFinished`，
///   严禁透传 `response.content` 及任何 `ReasoningOpaque`/`signature`/`payload`/`item_id`/`data`；
/// - `RedactedThinking` 块开启只投影为 `redacted_thinking { stepIndex, blockIndex }` 位置提示，
///   丢弃 `opaque`（`protocol`/`payload`/`item_id`）全部字段；
/// - 工具入参与输出在投影时经 `security-redact` 脱敏，与 Trace 落盘规则一致。
#[must_use]
pub fn project_agent_event(event: &AgentEvent) -> Option<ChatStreamEvent> {
    match event {
        AgentEvent::RunStarted { .. } => Some(ChatStreamEvent::RunStarted),
        AgentEvent::UserMessagePersisted {
            message_id,
            turn_seq,
            created_at_ms,
            ..
        } => Some(ChatStreamEvent::UserMessageCommitted {
            message_id: message_id.clone(),
            turn_seq: *turn_seq,
            created_at_ms: *created_at_ms,
        }),
        AgentEvent::StepStarted {
            step_index, model, ..
        } => Some(ChatStreamEvent::StepStarted {
            step_index: *step_index,
            model: non_blank_model(model.as_deref()),
        }),
        AgentEvent::StepAttemptFailed { .. }
        | AgentEvent::StepRetryScheduled { .. }
        | AgentEvent::StepRetryResolved { .. } => project_retry_event(event),
        AgentEvent::ModelCompleted {
            step_index,
            response,
            model,
            first_token_ms,
            model_duration_ms,
            cost_micro_usd,
            ..
        } => Some(ChatStreamEvent::ModelFinished {
            step_index: *step_index,
            model: non_blank_model(model.as_deref())
                .or_else(|| non_blank_model(response.model.as_deref())),
            first_token_ms: *first_token_ms,
            model_duration_ms: *model_duration_ms,
            usage: TokenUsageDto::from(response.usage),
            stop_reason: Some(StopReasonDto::from(&response.stop_reason)),
            cost_micro_usd: *cost_micro_usd,
        }),
        AgentEvent::ModelStream {
            step_index, event, ..
        } => project_model_stream_event(*step_index, event),
        AgentEvent::ToolCallStarted {
            step_index,
            tool_use_id,
            tool_name,
            arguments,
            ..
        } => Some(ChatStreamEvent::ToolCallStarted {
            step_index: *step_index,
            tool_use_id: tool_use_id.clone(),
            tool_name: tool_name.clone(),
            arguments: security_redact::redact_json_value(arguments),
        }),
        AgentEvent::ToolCallFinished {
            step_index,
            tool_use_id,
            tool_name,
            output,
            duration_ms,
            ..
        } => Some(ChatStreamEvent::ToolCallFinished {
            step_index: *step_index,
            tool_use_id: tool_use_id.clone(),
            tool_name: tool_name.clone(),
            output: ToolOutputDto::redacted(output),
            duration_ms: *duration_ms,
        }),
        AgentEvent::StepFinished {
            step_index,
            duration_ms,
            first_token_ms,
            model_duration_ms,
            usage,
            stop_reason,
            model,
            cost_micro_usd,
            ..
        } => Some(ChatStreamEvent::StepFinished {
            step_index: *step_index,
            duration_ms: *duration_ms,
            first_token_ms: *first_token_ms,
            model_duration_ms: *model_duration_ms,
            usage: TokenUsageDto::from(*usage),
            stop_reason: stop_reason.as_ref().map(StopReasonDto::from),
            model: non_blank_model(model.as_deref()),
            cost_micro_usd: *cost_micro_usd,
        }),
        AgentEvent::ApprovalRequested { request } => Some(project_approval_requested(request)),
        AgentEvent::ApprovalResolved {
            step_index,
            tool_use_id,
            approved,
            reason,
            ..
        } => Some(ChatStreamEvent::ApprovalResolved {
            step_index: *step_index,
            tool_use_id: tool_use_id.clone(),
            approved: *approved,
            reason: reason.as_deref().map(security_redact::redact_text),
        }),
        // 增量须先经有状态 `ToolOutputLineRedactor` 行缓冲脱敏才能下发（runtime 拦截处理），
        // 无状态的 `project_agent_event` 不得直接透传原始增量。
        AgentEvent::RunFinished { .. } | AgentEvent::ToolOutputDelta { .. } => None,
        AgentEvent::ContextStatusUpdated {
            step_index,
            telemetry,
            ..
        } => Some(ChatStreamEvent::ContextStatusUpdated {
            step_index: *step_index,
            status: ContextStatusDto::from(*telemetry),
        }),
        AgentEvent::ContextCompactionStarted { trigger_kind, .. } => {
            Some(ChatStreamEvent::ContextCompactionStarted {
                trigger_kind: CompactionTriggerKindDto::from(*trigger_kind),
            })
        }
        AgentEvent::ContextCompacted { record, .. } => Some(ChatStreamEvent::ContextCompacted {
            compaction: SessionCompactionDto::from_record(record),
        }),
        AgentEvent::ContextCompactionFailed {
            trigger_kind,
            error,
            ..
        } => Some(ChatStreamEvent::ContextCompactionFailed {
            trigger_kind: CompactionTriggerKindDto::from(*trigger_kind),
            error: security_redact::redact_text(error),
        }),
    }
}
