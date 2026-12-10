//! 单轮控制流、跨步共享状态载体 `TurnState` 与终态事件发射辅助。

use std::sync::Arc;

use crate::error::CoreError;
use crate::ir::{
    AgentEvent, Message, Role, RunOutcome, RunResult, StoredMessage, TokenUsage, ToolDefinition,
    TurnOutcomeRecord,
};
use crate::spi::{Hook, Storage};
use crate::sync::ignore_cleanup_err;

use super::defaults::now_unix_ms;
use super::trace::TraceScope;

/// 单步内部阶段控制流：以 `Box` 包装终态结果，避免异步状态机栈帧膨胀并消除 `clippy::result_large_err`。
pub(super) enum StepFlow<T> {
    Continue(T),
    Finish(Box<Result<RunResult, CoreError>>),
}

impl<T> StepFlow<T> {
    pub(super) fn finish(terminal: Result<RunResult, CoreError>) -> Self {
        Self::Finish(Box::new(terminal))
    }
}

/// 单轮循环内跨步骤共享的状态载体，减少各阶段辅助函数的参数膨胀。
pub(super) struct TurnState {
    pub(super) session_id: String,
    pub(super) total_usage: TokenUsage,
    pub(super) turn_messages: Vec<Message>,
    pub(super) steps_completed: u32,
    pub(super) history: Vec<StoredMessage>,
    pub(super) next_seq: u64,
    pub(super) tool_definitions: Vec<ToolDefinition>,
    pub(super) scope: TraceScope,
    /// 本轮末次成功落盘的 `TraceEntry.created_at_ms`（终态时间最高优先级，与历史投影同源）。
    pub(super) last_trace_persisted_at_ms: Option<i64>,
    /// 本轮末次成功落盘的 `Role::Assistant` 消息 `created_at_ms`（仅无轨迹时兜底）。
    pub(super) last_assistant_msg_persisted_at_ms: Option<i64>,
}

impl TurnState {
    pub(super) fn record_assistant_persisted(&mut self, batch: &[StoredMessage]) {
        if let Some(ts) = batch
            .iter()
            .rev()
            .find(|item| item.message.role == Role::Assistant)
            .map(|item| item.created_at_ms)
        {
            self.last_assistant_msg_persisted_at_ms = Some(ts);
        }
    }

    pub(super) fn record_trace_persisted(&mut self, created_at_ms: i64) {
        self.last_trace_persisted_at_ms = Some(created_at_ms);
    }

    pub(super) fn resolved_finished_at_ms(&self) -> i64 {
        self.last_trace_persisted_at_ms
            .or(self.last_assistant_msg_persisted_at_ms)
            .unwrap_or_else(now_unix_ms)
    }

    async fn persist_turn_outcome(
        &self,
        storage: &dyn Storage,
        outcome: RunOutcome,
        finished_at_ms: i64,
    ) {
        let record = TurnOutcomeRecord {
            session_id: self.scope.session_id.clone(),
            turn_seq: self.scope.turn_seq,
            run_id: self.scope.run_id.clone(),
            outcome,
            finished_at_ms,
        };
        // 单次尽力落盘：不覆盖原始取消状态或上游错误，保持既有故障降级语义（ADR-0024 第 2 节）。
        ignore_cleanup_err(storage.record_turn_outcome(&record).await);
    }

    pub(super) async fn finish_cancelled<F>(
        &mut self,
        storage: &dyn Storage,
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        let finished_at_ms = self.resolved_finished_at_ms();
        self.persist_turn_outcome(storage, RunOutcome::Cancelled, finished_at_ms)
            .await;
        finish_cancelled(
            hooks,
            event_sink,
            self.session_id.clone(),
            std::mem::take(&mut self.turn_messages),
            self.steps_completed,
            self.total_usage,
            finished_at_ms,
        )
        .await
    }

    pub(super) async fn finish_failed<F>(
        &self,
        storage: &dyn Storage,
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
        err: CoreError,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        let finished_at_ms = self.resolved_finished_at_ms();
        self.persist_turn_outcome(
            storage,
            RunOutcome::Failed {
                error: err.to_string(),
            },
            finished_at_ms,
        )
        .await;
        finish_failed(
            hooks,
            event_sink,
            &self.session_id,
            self.total_usage,
            finished_at_ms,
            err,
        )
        .await
    }

    pub(super) async fn finish_completed<F>(
        self,
        storage: &dyn Storage,
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        let finished_at_ms = self.resolved_finished_at_ms();
        self.persist_turn_outcome(storage, RunOutcome::Completed, finished_at_ms)
            .await;
        emit_event(
            hooks,
            event_sink,
            AgentEvent::RunFinished {
                session_id: self.session_id.clone(),
                outcome: RunOutcome::Completed,
                usage: self.total_usage,
                finished_at_ms,
            },
        )
        .await;
        Ok(RunResult {
            session_id: self.session_id,
            outcome: RunOutcome::Completed,
            messages: self.turn_messages,
            steps_completed: self.steps_completed,
            usage: self.total_usage,
        })
    }

    pub(super) async fn finish_max_steps<F>(
        self,
        storage: &dyn Storage,
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        let finished_at_ms = self.resolved_finished_at_ms();
        self.persist_turn_outcome(storage, RunOutcome::MaxStepsExceeded, finished_at_ms)
            .await;
        emit_event(
            hooks,
            event_sink,
            AgentEvent::RunFinished {
                session_id: self.session_id.clone(),
                outcome: RunOutcome::MaxStepsExceeded,
                usage: self.total_usage,
                finished_at_ms,
            },
        )
        .await;
        Ok(RunResult {
            session_id: self.session_id,
            outcome: RunOutcome::MaxStepsExceeded,
            messages: self.turn_messages,
            steps_completed: self.steps_completed,
            usage: self.total_usage,
        })
    }
}

pub(super) async fn emit_event<F>(hooks: &[Arc<dyn Hook>], event_sink: &mut F, event: AgentEvent)
where
    F: FnMut(&AgentEvent),
{
    for hook in hooks {
        hook.on_event(&event).await;
    }
    event_sink(&event);
}

pub(super) async fn finish_cancelled<F>(
    hooks: &[Arc<dyn Hook>],
    event_sink: &mut F,
    session_id: String,
    messages: Vec<Message>,
    steps_completed: u32,
    usage: TokenUsage,
    finished_at_ms: i64,
) -> Result<RunResult, CoreError>
where
    F: FnMut(&AgentEvent),
{
    emit_event(
        hooks,
        event_sink,
        AgentEvent::RunFinished {
            session_id: session_id.clone(),
            outcome: RunOutcome::Cancelled,
            usage,
            finished_at_ms,
        },
    )
    .await;
    Ok(RunResult {
        session_id,
        outcome: RunOutcome::Cancelled,
        messages,
        steps_completed,
        usage,
    })
}

pub(super) async fn finish_failed<F>(
    hooks: &[Arc<dyn Hook>],
    event_sink: &mut F,
    session_id: &str,
    usage: TokenUsage,
    finished_at_ms: i64,
    err: CoreError,
) -> Result<RunResult, CoreError>
where
    F: FnMut(&AgentEvent),
{
    emit_event(
        hooks,
        event_sink,
        AgentEvent::RunFinished {
            session_id: session_id.to_owned(),
            outcome: RunOutcome::Failed {
                error: err.to_string(),
            },
            usage,
            finished_at_ms,
        },
    )
    .await;
    Err(err)
}
