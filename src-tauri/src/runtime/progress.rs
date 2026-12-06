//! 单次运行内跨末位 `Hook::before_model` 与 `event_sink` 的实时模型进度追踪器（ADR-0019 第 1 节）。

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_core::{
    AgentEvent, BoxFuture, CoreError, Hook, ModelRequest, ModelStreamEvent, StreamBlockDelta,
    StreamBlockKind,
};

use crate::dto::{
    ChatStreamEvent, non_blank_model, project_agent_event, project_message_start_usage,
    project_partial_usage,
};

#[derive(Debug, Default)]
struct LiveModelProgressState {
    step_index: Option<u32>,
    step_started: Option<Instant>,
    initial_model: Option<String>,
    model_started: Option<Instant>,
    pending_rewritten_model: Option<String>,
    first_token_sent: bool,
}

impl LiveModelProgressState {
    fn reset_step(&mut self, step_index: u32, initial_model: Option<String>) {
        self.step_index = Some(step_index);
        self.step_started = Some(Instant::now());
        self.initial_model = initial_model;
        self.model_started = None;
        self.pending_rewritten_model = None;
        self.first_token_sent = false;
    }
}

struct LiveModelProgressHook {
    state: Arc<Mutex<LiveModelProgressState>>,
}

impl Hook for LiveModelProgressHook {
    fn before_model<'a>(
        &'a self,
        step_index: u32,
        request: &'a mut ModelRequest,
    ) -> BoxFuture<'a, Result<(), CoreError>> {
        let rewritten = non_blank_model(Some(&request.model));
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.step_index != Some(step_index) {
            guard.reset_step(step_index, None);
        }
        guard.model_started = Some(Instant::now());
        guard.pending_rewritten_model = rewritten
            .filter(|candidate| guard.initial_model.as_deref() != Some(candidate.as_str()));
        drop(guard);
        Box::pin(std::future::ready(Ok(())))
    }
}

/// 单次运行内跨末位 `Hook::before_model` 与 `event_sink` 的实时模型进度追踪器（ADR-0019 第 1 节）。
///
/// 复用与 `agent-core::runtime::is_first_token_event` 一致的首字判据，在每步首次收到有效输出时
/// 立即产出带 `first_token_ms` 的 `ModelProgress`（严格先于对应增量事件），并在未被 `MessageStart`
/// 刷新前透传前序 `before_model` 改写的非空白模型名。
#[derive(Debug, Default, Clone)]
pub struct LiveModelProgressTracker {
    state: Arc<Mutex<LiveModelProgressState>>,
}

impl LiveModelProgressTracker {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// 返回应追加在 `run_hooks` 末位的轻量 `Hook::before_model`。
    #[must_use]
    pub fn hook(&self) -> Arc<dyn Hook> {
        Arc::new(LiveModelProgressHook {
            state: Arc::clone(&self.state),
        })
    }

    /// 将单条内核 `AgentEvent` 投影为按严格顺序下发给前端的 0..=2 条 `ChatStreamEvent`。
    #[must_use]
    pub fn project_event(&self, event: &AgentEvent) -> Vec<ChatStreamEvent> {
        match event {
            AgentEvent::StepStarted {
                step_index, model, ..
            } => {
                let mut guard = self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.reset_step(*step_index, non_blank_model(model.as_deref()));
                drop(guard);
                project_agent_event(event).into_iter().collect()
            }
            AgentEvent::ModelStream {
                step_index,
                event: stream_event,
                ..
            } => self.project_model_stream(*step_index, event, stream_event),
            AgentEvent::ModelCompleted { .. } | AgentEvent::StepFinished { .. } => {
                let mut guard = self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                guard.model_started = None;
                guard.pending_rewritten_model = None;
                drop(guard);
                project_agent_event(event).into_iter().collect()
            }
            _ => project_agent_event(event).into_iter().collect(),
        }
    }

    fn project_model_stream(
        &self,
        step_index: u32,
        full_event: &AgentEvent,
        stream_event: &ModelStreamEvent,
    ) -> Vec<ChatStreamEvent> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.step_index != Some(step_index) {
            guard.reset_step(step_index, None);
        }

        match stream_event {
            ModelStreamEvent::MessageStart { model, usage, .. } => {
                let upstream_model = non_blank_model(model.as_deref());
                let effective_model = if upstream_model.is_some() {
                    guard.pending_rewritten_model = None;
                    upstream_model
                } else {
                    guard.pending_rewritten_model.take()
                };
                let partial_usage = usage.as_ref().and_then(project_message_start_usage);
                drop(guard);
                if effective_model.is_none() && partial_usage.is_none() {
                    Vec::new()
                } else {
                    vec![ChatStreamEvent::ModelProgress {
                        step_index,
                        model: effective_model,
                        first_token_ms: None,
                        usage: partial_usage,
                    }]
                }
            }
            ModelStreamEvent::MessageDelta { usage, .. } => {
                let rewritten = guard.pending_rewritten_model.take();
                let partial_usage = usage.as_ref().and_then(project_partial_usage);
                drop(guard);
                if rewritten.is_none() && partial_usage.is_none() {
                    Vec::new()
                } else {
                    vec![ChatStreamEvent::ModelProgress {
                        step_index,
                        model: rewritten,
                        first_token_ms: None,
                        usage: partial_usage,
                    }]
                }
            }
            _ if is_first_token_stream_event(stream_event) => {
                let mut out = Vec::with_capacity(2);
                if !guard.first_token_sent {
                    guard.first_token_sent = true;
                    let started = guard.model_started.or(guard.step_started);
                    let first_token_ms = started.map_or(0, |t| duration_to_ms(t.elapsed()));
                    let rewritten = guard.pending_rewritten_model.take();
                    out.push(ChatStreamEvent::ModelProgress {
                        step_index,
                        model: rewritten,
                        first_token_ms: Some(first_token_ms),
                        usage: None,
                    });
                }
                drop(guard);
                if let Some(projected) = project_agent_event(full_event) {
                    out.push(projected);
                }
                out
            }
            _ => {
                drop(guard);
                project_agent_event(full_event).into_iter().collect()
            }
        }
    }
}

/// 与 `agent-core::runtime::is_first_token_event` 保持逐项一致的首字内容判定（ADR-0018/0019）。
///
/// 对 `ModelStreamEvent`、`StreamBlockDelta` 与 `StreamBlockKind` 均采用穷尽匹配（禁 `_ =>` 通配），
/// 新增流事件变体时由编译器强制同步首字判据。
fn is_first_token_stream_event(event: &ModelStreamEvent) -> bool {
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

/// 毫秒耗时饱和钳位到 `i64::MAX`，与 `agent-core::runtime::duration_to_ms` 一致。
fn duration_to_ms(duration: Duration) -> u64 {
    let max = u128::from(i64::MAX.unsigned_abs());
    u64::try_from(duration.as_millis().min(max)).unwrap_or(u64::MAX)
}
