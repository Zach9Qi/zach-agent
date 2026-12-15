//! 历史会话检查点可续跑判定纯函数（`session_projection` 与 `ChatRuntime::resume_session` 唯一同源入口，ADR-0034 第 4 节）。

use agent_core::{Role, StopReason, StoredMessage, TraceEntry, TraceStepStatus, TurnOutcomeRecord};

use crate::dto::RunFinishedOutcomeDto;

use super::{effective_turn_outcome, order_turn_traces, outcome_to_dto};

/// 判定会话末回合可续跑时的检查点锚点。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResumableTurnCheckpoint {
    /// 末回合锚定的 `Role::User` 消息序号（用于 `TurnRequest.pre_persisted_user_seq`）。
    pub last_user_seq: u64,
    /// 本轮续跑起始 `step_index`（取该 `turn_seq` 已落盘 Trace 最大 `step_index + 1`，无 Trace 时为 `0`）。
    pub next_step_index: u32,
}

/// 唯一可续跑判定纯函数（ADR-0034 第 4 节）：
/// 无活跃独占槽位、存在末条 `Role::User`（记 `last_user_seq`）、末条持久化消息角色为 `Role::User | Role::Tool`，
/// 且按 `turn_seq == last_user_seq` 匹配的有效终态不存在或为 `Failed | Cancelled | MaxStepsExceeded`（非 `Completed`）。
#[must_use]
pub fn resolve_resumable_turn_checkpoint(
    stored_messages: &[StoredMessage],
    traces: &[TraceEntry],
    turn_outcomes: &[TurnOutcomeRecord],
    has_exclusive_slot: bool,
) -> Option<ResumableTurnCheckpoint> {
    if has_exclusive_slot {
        return None;
    }
    let mut sorted: Vec<&StoredMessage> = stored_messages.iter().collect();
    sorted.sort_by(|a, b| {
        a.seq
            .cmp(&b.seq)
            .then(a.created_at_ms.cmp(&b.created_at_ms))
            .then(a.id.cmp(&b.id))
    });
    let last_msg = sorted.last()?;
    if !matches!(last_msg.message.role, Role::User | Role::Tool) {
        return None;
    }
    let last_user_seq = sorted
        .iter()
        .rev()
        .find(|m| m.message.role == Role::User)?
        .seq;

    let mut turn_traces: Vec<&TraceEntry> = traces
        .iter()
        .filter(|t| t.turn_seq == last_user_seq)
        .collect();
    order_turn_traces(&mut turn_traces);

    let mut latest_outcome: Option<&TurnOutcomeRecord> = None;
    for record in turn_outcomes {
        if record.turn_seq == last_user_seq
            && latest_outcome.is_none_or(|cur| record.finished_at_ms >= cur.finished_at_ms)
        {
            latest_outcome = Some(record);
        }
    }

    let effective_outcome = effective_turn_outcome(&turn_traces, latest_outcome)
        .map(|record| outcome_to_dto(&record.outcome))
        .or_else(|| {
            let last_trace = turn_traces.last()?;
            match last_trace.status {
                TraceStepStatus::Failed => Some(RunFinishedOutcomeDto::Failed),
                TraceStepStatus::Cancelled => Some(RunFinishedOutcomeDto::Cancelled),
                TraceStepStatus::Completed => match last_trace.stop_reason {
                    Some(StopReason::ToolUse) => Some(RunFinishedOutcomeDto::MaxStepsExceeded),
                    Some(StopReason::ContextWindowExceeded) | None => None,
                    Some(_) => Some(RunFinishedOutcomeDto::Completed),
                },
            }
        });
    if effective_outcome == Some(RunFinishedOutcomeDto::Completed) {
        return None;
    }

    let next_step_index = turn_traces
        .iter()
        .map(|t| t.step_index)
        .max()
        .map_or(0, |m| m.saturating_add(1));
    Some(ResumableTurnCheckpoint {
        last_user_seq,
        next_step_index,
    })
}

/// 判定会话当前是否满足检查点续跑条件（直接委托 [`resolve_resumable_turn_checkpoint`]）。
#[must_use]
pub fn is_session_resumable(
    stored_messages: &[StoredMessage],
    traces: &[TraceEntry],
    turn_outcomes: &[TurnOutcomeRecord],
    has_exclusive_slot: bool,
) -> bool {
    resolve_resumable_turn_checkpoint(stored_messages, traces, turn_outcomes, has_exclusive_slot)
        .is_some()
}
