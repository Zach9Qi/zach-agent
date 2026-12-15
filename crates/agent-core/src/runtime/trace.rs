//! 单步执行 Trace 累积、首字/模型耗时计时与 Trace 持久化提交。

use std::time::{Duration, Instant};

use crate::error::CoreError;
use crate::ir::{
    AgentEvent, ModelResponse, ModelStreamEvent, StopReason, StreamBlockDelta, StreamBlockKind,
    TokenUsage, ToolOutput, TraceAttemptRecord, TraceAttemptStatus, TraceEntry, TraceStepStatus,
    TraceToolRecord, TraceToolStatus,
};
use crate::spi::ToolCallContext;

use super::AgentRuntime;
use super::defaults::now_unix_ms;

/// 同一轮内所有 Trace 共享的关联键。
pub(super) struct TraceScope {
    pub(super) session_id: String,
    pub(super) run_id: String,
    pub(super) turn_seq: u64,
}

/// 单步的计时与观测累积器；耗时扣除人工审批挂起时间。
pub(super) struct StepTrace {
    pub(super) step_index: u32,
    started: Instant,
    excluded_wait: Duration,
    model_started: Option<Instant>,
    pub(super) first_token_ms: Option<u64>,
    model_duration_ms: Option<u64>,
    request_model: String,
    pub(super) model: Option<String>,
    stop_reason: Option<StopReason>,
    pub(super) usage: TokenUsage,
    pub(super) cost_micro_usd: Option<u64>,
    tool_calls: Vec<TraceToolRecord>,
    attempts: Vec<TraceAttemptRecord>,
    next_attempt_index: u32,
    active_attempt_index: Option<u32>,
    context_through_seq: Option<u64>,
    pub(super) context_hard_truncated: bool,
    context_compaction_id: Option<String>,
    context_fingerprint: Option<String>,
    pub(super) overflow_attempted: bool,
}

impl StepTrace {
    pub(super) fn new(step_index: u32, model: String) -> Self {
        Self {
            step_index,
            started: Instant::now(),
            excluded_wait: Duration::ZERO,
            model_started: None,
            first_token_ms: None,
            model_duration_ms: None,
            request_model: model.clone(),
            model: Some(model),
            stop_reason: None,
            usage: TokenUsage::default(),
            cost_micro_usd: None,
            tool_calls: Vec::new(),
            attempts: Vec::new(),
            next_attempt_index: 0,
            active_attempt_index: None,
            context_through_seq: None,
            context_hard_truncated: false,
            context_compaction_id: None,
            context_fingerprint: None,
            overflow_attempted: false,
        }
    }

    pub(super) fn observe_context(&mut self, hard_truncated: bool, compaction_id: Option<&str>) {
        self.context_hard_truncated = hard_truncated;
        self.context_compaction_id = compaction_id.map(ToOwned::to_owned);
    }

    pub(super) fn set_context_through_seq(&mut self, seq: Option<u64>) {
        self.context_through_seq = seq;
    }

    pub(super) fn observe_context_fingerprint(&mut self, fingerprint: String) {
        self.context_fingerprint = Some(fingerprint);
    }

    pub(super) fn reset_for_retry(&mut self, default_model: &str) {
        self.model_started = None;
        self.first_token_ms = None;
        self.model_duration_ms = None;
        self.request_model = default_model.to_owned();
        self.model = Some(default_model.to_owned());
        self.stop_reason = None;
        self.usage = TokenUsage::default();
        self.cost_micro_usd = None;
        self.context_through_seq = None;
        self.context_hard_truncated = false;
        self.context_compaction_id = None;
        self.context_fingerprint = None;
        self.active_attempt_index = None;
    }

    /// 开启本步内的一次模型调用尝试：重置当次调用计时指标并分配单调递增的 0-based `attempt_index`。
    pub(super) fn begin_attempt(&mut self, request_model: &str) -> u32 {
        self.first_token_ms = None;
        self.model_duration_ms = None;
        self.stop_reason = None;
        self.usage = TokenUsage::default();
        self.cost_micro_usd = None;
        if !request_model.trim().is_empty() {
            self.model = Some(request_model.to_owned());
        }
        let attempt_index = self.next_attempt_index;
        self.next_attempt_index = self.next_attempt_index.saturating_add(1);
        self.active_attempt_index = Some(attempt_index);
        self.begin_model_call();
        attempt_index
    }

    pub(super) fn peek_next_attempt_index(&self) -> u32 {
        self.next_attempt_index
    }

    fn attempt_model_label(&self) -> String {
        self.model
            .clone()
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| self.request_model.clone())
    }

    /// 冻结成功尝试的计时与响应元数据；若此前存在失败尝试，补记最终 `Completed` 尝试记录。
    pub(super) fn finish_attempt_success(
        &mut self,
        response: &ModelResponse,
        had_partial_output: bool,
    ) -> u64 {
        let duration_ms = self.finish_model_call();
        self.observe_response(response);
        let attempt_index = self.active_attempt_index.take().unwrap_or(0);
        if !self.attempts.is_empty() {
            self.attempts.push(TraceAttemptRecord {
                attempt_index,
                model: self.attempt_model_label(),
                status: TraceAttemptStatus::Completed,
                error_code: None,
                error_message: None,
                duration_ms,
                first_token_ms: self.first_token_ms,
                had_partial_output,
                created_at_ms: now_unix_ms(),
            });
        }
        duration_ms
    }

    /// 冻结并隔离失败尝试，将其记入 `attempts` 返回记录副本供 `StepAttemptFailed` 广播。
    pub(super) fn finish_attempt_failed(
        &mut self,
        err: &CoreError,
        had_partial_output: bool,
    ) -> TraceAttemptRecord {
        let duration_ms = self.finish_model_call();
        let attempt_index = self.active_attempt_index.take().unwrap_or(0);
        let (error_code, error_message) = match err {
            CoreError::Provider { code, message, .. } => (code.clone(), message.clone()),
            other => (None, other.to_string()),
        };
        let record = TraceAttemptRecord {
            attempt_index,
            model: self.attempt_model_label(),
            status: TraceAttemptStatus::Failed,
            error_code,
            error_message: Some(error_message),
            duration_ms,
            first_token_ms: self.first_token_ms,
            had_partial_output,
            created_at_ms: now_unix_ms(),
        };
        self.attempts.push(record.clone());
        record
    }

    /// 冻结被取消的模型尝试并记入 `attempts`。
    pub(super) fn finish_attempt_cancelled(&mut self, had_partial_output: bool) {
        let duration_ms = self.finish_model_call();
        let attempt_index = self.active_attempt_index.take().unwrap_or(0);
        self.attempts.push(TraceAttemptRecord {
            attempt_index,
            model: self.attempt_model_label(),
            status: TraceAttemptStatus::Cancelled,
            error_code: None,
            error_message: None,
            duration_ms,
            first_token_ms: self.first_token_ms,
            had_partial_output,
            created_at_ms: now_unix_ms(),
        });
    }

    pub(super) fn observe_request_model(&mut self, model: &str) {
        if !model.trim().is_empty() {
            self.request_model = model.to_owned();
            self.model = Some(model.to_owned());
        }
    }

    pub(super) fn observe_model(&mut self, model: &str) {
        if !model.trim().is_empty() {
            self.model = Some(model.to_owned());
        }
    }

    pub(super) fn request_model(&self) -> &str {
        &self.request_model
    }

    pub(super) fn observe_cost(&mut self, cost_micro_usd: Option<u64>) {
        self.cost_micro_usd = cost_micro_usd;
    }

    pub(super) fn begin_model_call(&mut self) {
        self.model_started = Some(Instant::now());
    }

    /// 消费已通过 `ResponseAccumulator::push` 校验的流式事件：同步刷新上游实际模型并记录首个内容块 TTFT。
    pub(super) fn observe_stream_event(&mut self, event: &ModelStreamEvent) {
        if let ModelStreamEvent::MessageStart {
            model: Some(model), ..
        } = event
        {
            self.observe_model(model);
        }
        if self.first_token_ms.is_none()
            && is_first_token_event(event)
            && let Some(started) = self.model_started
        {
            self.first_token_ms = Some(duration_to_ms(started.elapsed()));
        }
    }

    /// 冻结模型阶段耗时（正常完成或模型阶段取消/报错），并保证 `model_duration_ms >= first_token_ms`。
    pub(super) fn finish_model_call(&mut self) -> u64 {
        if let Some(existing) = self.model_duration_ms {
            return existing;
        }
        let Some(started) = self.model_started.take() else {
            return 0;
        };
        let elapsed = duration_to_ms(started.elapsed()).max(self.first_token_ms.unwrap_or(0));
        self.model_duration_ms = Some(elapsed);
        elapsed
    }

    pub(super) fn observe_response(&mut self, response: &ModelResponse) {
        if let Some(model) = &response.model {
            self.observe_model(model);
        }
        self.stop_reason = Some(response.stop_reason.clone());
        self.usage = response.usage;
    }

    pub(super) fn exclude_wait(&mut self, wait: Duration) {
        self.excluded_wait = self.excluded_wait.saturating_add(wait);
    }

    pub(super) fn record_tool(
        &mut self,
        call: &ToolCallContext,
        output: ToolOutput,
        duration_ms: u64,
    ) {
        let status = if output.is_error {
            TraceToolStatus::Error
        } else {
            TraceToolStatus::Completed
        };
        self.push_tool(call, output, duration_ms, status);
    }

    /// 被用户停止打断的工具：状态固定 `Cancelled`，与出参 `is_error` 无关（ADR-0011 第 1 节）。
    pub(super) fn record_cancelled_tool(
        &mut self,
        call: &ToolCallContext,
        output: ToolOutput,
        duration_ms: u64,
    ) {
        self.push_tool(call, output, duration_ms, TraceToolStatus::Cancelled);
    }

    fn push_tool(
        &mut self,
        call: &ToolCallContext,
        output: ToolOutput,
        duration_ms: u64,
        status: TraceToolStatus,
    ) {
        self.tool_calls.push(TraceToolRecord {
            tool_use_id: call.tool_use_id.clone(),
            tool_name: call.tool_name.clone(),
            arguments: call.arguments.clone(),
            output,
            duration_ms,
            status,
        });
    }

    pub(super) fn to_entry(
        &self,
        scope: &TraceScope,
        status: TraceStepStatus,
        error: Option<String>,
    ) -> TraceEntry {
        let duration_ms = duration_to_ms(self.started.elapsed().saturating_sub(self.excluded_wait))
            .max(self.model_duration_ms.unwrap_or(0));
        TraceEntry {
            id: format!("{}:step:{}", scope.run_id, self.step_index),
            session_id: scope.session_id.clone(),
            run_id: scope.run_id.clone(),
            turn_seq: scope.turn_seq,
            step_index: self.step_index,
            status,
            error,
            request_model: (!self.request_model.trim().is_empty())
                .then(|| self.request_model.clone()),
            model: self.model.clone(),
            duration_ms,
            first_token_ms: self.first_token_ms,
            model_duration_ms: self.model_duration_ms,
            stop_reason: self.stop_reason.clone(),
            usage: self.usage,
            tool_calls: self.tool_calls.clone(),
            context_through_seq: self.context_through_seq,
            context_hard_truncated: self.context_hard_truncated,
            context_compaction_id: self.context_compaction_id.clone(),
            context_fingerprint: self.context_fingerprint.clone(),
            cost_micro_usd: self.cost_micro_usd,
            attempts: self.attempts.clone(),
            created_at_ms: now_unix_ms(),
        }
    }
}

/// 判定某条流式事件是否构成“首个实际模型输出内容”（ADR-0018 第 1 节 / ADR-0019 第 1 节）：
/// 仅非空 `Text`/`Thinking`/`ToolInputJson` 增量，或 `ToolUse`/`RedactedThinking` 块开启触发 TTFT；
/// `MessageStart`、空 `BlockStart(Text | Thinking)`、空增量与 `ThinkingOpaque` 不触发。
///
/// 对 `ModelStreamEvent`、`StreamBlockDelta` 与 `StreamBlockKind` 均采用穷尽匹配（禁 `_ =>` 通配），
/// 新增流事件变体时由编译器强制同步首字判据。
#[must_use]
pub fn is_first_token_event(event: &ModelStreamEvent) -> bool {
    match event {
        ModelStreamEvent::BlockDelta { delta, .. } => match delta {
            StreamBlockDelta::Text(text)
            | StreamBlockDelta::Thinking(text)
            | StreamBlockDelta::ToolInputJson(text) => !text.is_empty(),
            StreamBlockDelta::ThinkingOpaque(_) => false,
        },
        ModelStreamEvent::BlockStart { kind, .. } => match kind {
            StreamBlockKind::ToolUse { .. } | StreamBlockKind::RedactedThinking { .. } => true,
            StreamBlockKind::Text | StreamBlockKind::Thinking => false,
        },
        ModelStreamEvent::MessageStart { .. }
        | ModelStreamEvent::BlockStop { .. }
        | ModelStreamEvent::MessageDelta { .. }
        | ModelStreamEvent::MessageStop => false,
    }
}

/// 毫秒耗时饱和钳位到 `i64::MAX`，与 SQLite `INTEGER` 列取值范围一致。
#[must_use]
pub fn duration_to_ms(duration: Duration) -> u64 {
    let max = u128::from(i64::MAX.unsigned_abs());
    u64::try_from(duration.as_millis().min(max)).unwrap_or(u64::MAX)
}

impl AgentRuntime {
    /// 正常步末：在配对消息落盘成功后写入 `Completed` Trace，并返回携带同一份
    /// 耗时、用量与停止原因的 `StepFinished` 事件与落盘毫秒时间戳。Trace 写入失败直接上抛，禁止兜底重试。
    pub(super) async fn commit_step_trace(
        &self,
        scope: &TraceScope,
        step: &StepTrace,
    ) -> Result<(AgentEvent, i64), CoreError> {
        let entry = step.to_entry(scope, TraceStepStatus::Completed, None);
        let created_at_ms = entry.created_at_ms;
        self.storage
            .append_traces(&scope.session_id, std::slice::from_ref(&entry))
            .await?;
        Ok((
            AgentEvent::StepFinished {
                session_id: scope.session_id.clone(),
                step_index: entry.step_index,
                duration_ms: entry.duration_ms,
                first_token_ms: entry.first_token_ms,
                model_duration_ms: entry.model_duration_ms,
                usage: entry.usage,
                stop_reason: entry.stop_reason,
                model: entry.model,
                cost_micro_usd: entry.cost_micro_usd,
            },
            created_at_ms,
        ))
    }

    /// 已入步的取消（`error == None`）或报错路径：构造部分 Trace 并单次尽力写入。
    /// 原始取消/错误优先，写入失败返回 `None`，写入成功返回落盘时间戳供 `TurnState` 记录。
    pub(super) async fn record_aborted_step(
        &self,
        scope: &TraceScope,
        step: &StepTrace,
        error: Option<&CoreError>,
    ) -> Option<i64> {
        let (status, message) = match error {
            Some(err) => (TraceStepStatus::Failed, Some(err.to_string())),
            None => (TraceStepStatus::Cancelled, None),
        };
        let entry = step.to_entry(scope, status, message);
        let created_at_ms = entry.created_at_ms;
        match self
            .storage
            .append_traces(&scope.session_id, std::slice::from_ref(&entry))
            .await
        {
            Ok(()) => Some(created_at_ms),
            Err(_) => None,
        }
    }
}
