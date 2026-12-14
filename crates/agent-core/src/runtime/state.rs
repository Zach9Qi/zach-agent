//! 单轮控制流、跨步共享状态载体 `TurnState` 与终态事件发射辅助。

use std::sync::Arc;

use crate::compaction::{CompactionRecord, LastStepUsage};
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
    /// 当前会话最新持久化的压缩检查点。
    pub(super) latest_compaction: Option<CompactionRecord>,
    /// 最近一步正常完成且未经硬裁剪的真实模型用量锚点。
    pub(super) last_usage: Option<LastStepUsage>,
    /// 本轮连续压缩失败计数（`>= 2` 触发熔断，成功压缩后清零）。
    pub(super) consecutive_compaction_failures: u32,
    /// 当前步是否由上一步超窗恢复推进而来（防止连续无进展超窗死循环）。
    pub(super) awaiting_overflow_retry: bool,
    /// 本轮或最新压缩检查点确立的基线活跃技能 ID（LRU 从旧到新）。
    pub(super) base_active_skill_ids: Vec<String>,
    /// `history` 中需基于新增 `load_skill` 调用继续累加同步活跃技能的起始游标。
    pub(super) active_skill_history_cursor: usize,
}

impl TurnState {
    pub(super) fn record_assistant_persisted(&mut self, batch: &[StoredMessage]) -> Option<u64> {
        if let Some(item) = batch
            .iter()
            .rev()
            .find(|item| item.message.role == Role::Assistant)
        {
            self.last_assistant_msg_persisted_at_ms = Some(item.created_at_ms);
            Some(item.seq)
        } else {
            None
        }
    }

    pub(super) fn update_last_usage_after_step(
        &mut self,
        hard_truncated: bool,
        usage: TokenUsage,
        through_seq: Option<u64>,
    ) {
        self.last_usage = if !hard_truncated && usage.input_tokens > 0 {
            through_seq.map(|seq| LastStepUsage {
                through_seq: seq,
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                reasoning_tokens: usage.reasoning_tokens.unwrap_or(0),
            })
        } else {
            None
        };
    }

    pub(super) fn apply_compacted_record(&mut self, record: CompactionRecord) {
        self.base_active_skill_ids = record.details.active_skill_ids.clone();
        self.active_skill_history_cursor = self.history.len();
        self.latest_compaction = Some(record);
        self.last_usage = None;
        self.consecutive_compaction_failures = 0;
    }

    pub(super) fn current_active_skill_ids(&self) -> Vec<String> {
        let tail = self
            .history
            .get(self.active_skill_history_cursor..)
            .unwrap_or(&[]);
        crate::compaction::sync_active_skill_ids(&self.base_active_skill_ids, tail)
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

    async fn finish_ok<F>(
        &mut self,
        storage: &dyn Storage,
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
        outcome: RunOutcome,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        let finished_at_ms = self.resolved_finished_at_ms();
        self.persist_turn_outcome(storage, outcome.clone(), finished_at_ms)
            .await;
        emit_event(
            hooks,
            event_sink,
            AgentEvent::RunFinished {
                session_id: self.session_id.clone(),
                outcome: outcome.clone(),
                usage: self.total_usage,
                finished_at_ms,
            },
        )
        .await;
        Ok(RunResult {
            session_id: self.session_id.clone(),
            outcome,
            messages: std::mem::take(&mut self.turn_messages),
            steps_completed: self.steps_completed,
            usage: self.total_usage,
        })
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
        self.finish_ok(storage, hooks, event_sink, RunOutcome::Cancelled)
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
        &mut self,
        storage: &dyn Storage,
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        self.finish_ok(storage, hooks, event_sink, RunOutcome::Completed)
            .await
    }

    pub(super) async fn finish_max_steps<F>(
        &mut self,
        storage: &dyn Storage,
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        self.finish_ok(storage, hooks, event_sink, RunOutcome::MaxStepsExceeded)
            .await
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
