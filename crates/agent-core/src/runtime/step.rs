//! 单轮状态初始化、模型请求准备、流式响应消费与终步收口。

use std::sync::Arc;

use crate::accumulator::ResponseAccumulator;
use crate::cancel::CancelToken;
use crate::error::CoreError;
use crate::ir::{
    AgentEvent, ContentBlock, Message, ModelRequest, ModelResponse, Role, RunOutcome, RunResult,
    TokenUsage, ToolDefinition, ToolResultContent,
};
use crate::spi::{ContextInput, Hook};

use super::AgentRuntime;
use super::TurnRequest;
use super::defaults::{
    add_token_usage, last_user_seq, make_stored_batch, resolve_run_id, validate_turn_request,
};
use super::futures::{NextStreamEvent, race_cancel};
use super::tool_dispatch::ToolUseSpec;
use super::trace::{StepTrace, TraceScope};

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
    pub(super) history: Vec<Message>,
    pub(super) next_seq: u64,
    pub(super) tool_definitions: Vec<ToolDefinition>,
    pub(super) scope: TraceScope,
}

impl TurnState {
    pub(super) async fn finish_cancelled<F>(
        self,
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        finish_cancelled(
            hooks,
            event_sink,
            self.session_id,
            self.turn_messages,
            self.steps_completed,
            self.total_usage,
        )
        .await
    }

    pub(super) async fn finish_failed<F>(
        &self,
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
        err: CoreError,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        finish_failed(hooks, event_sink, &self.session_id, self.total_usage, err).await
    }

    pub(super) async fn finish_completed<F>(
        self,
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        emit_event(
            hooks,
            event_sink,
            AgentEvent::RunFinished {
                session_id: self.session_id.clone(),
                outcome: RunOutcome::Completed,
                usage: self.total_usage,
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
        hooks: &[Arc<dyn Hook>],
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent),
    {
        emit_event(
            hooks,
            event_sink,
            AgentEvent::RunFinished {
                session_id: self.session_id.clone(),
                outcome: RunOutcome::MaxStepsExceeded,
                usage: self.total_usage,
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
        },
    )
    .await;
    Err(err)
}

impl AgentRuntime {
    /// 启动校验、加载会话历史并将本轮入参原子落盘，构建 `TurnState`。
    pub(super) async fn init_turn_state<F>(
        &self,
        request: &TurnRequest,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StepFlow<TurnState>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let session_id = request.session_id.clone();
        let total_usage = TokenUsage::default();
        emit_event(
            &self.hooks,
            event_sink,
            AgentEvent::RunStarted {
                session_id: session_id.clone(),
            },
        )
        .await;

        if let Err(err) = validate_turn_request(request) {
            return StepFlow::finish(
                finish_failed(&self.hooks, event_sink, &session_id, total_usage, err).await,
            );
        }
        if cancel.is_cancelled() {
            return StepFlow::finish(
                finish_cancelled(
                    &self.hooks,
                    event_sink,
                    session_id,
                    Vec::new(),
                    0,
                    total_usage,
                )
                .await,
            );
        }

        let mut loaded = match race_cancel(cancel, self.storage.load_messages(&session_id)).await {
            Ok(messages) => messages,
            Err(CoreError::Cancelled) => {
                return StepFlow::finish(
                    finish_cancelled(
                        &self.hooks,
                        event_sink,
                        session_id,
                        Vec::new(),
                        0,
                        total_usage,
                    )
                    .await,
                );
            }
            Err(err) => {
                return StepFlow::finish(
                    finish_failed(&self.hooks, event_sink, &session_id, total_usage, err).await,
                );
            }
        };
        loaded.sort_by_key(|m| m.seq);
        let mut next_seq = loaded.last().map_or(0, |m| m.seq.saturating_add(1));
        let mut turn_seq = last_user_seq(&loaded).unwrap_or(0);
        let mut history: Vec<Message> = loaded.into_iter().map(|m| m.message).collect();

        if !request.messages.is_empty() {
            let initial_batch = make_stored_batch(&session_id, &mut next_seq, &request.messages);
            if let Some(seq) = last_user_seq(&initial_batch) {
                turn_seq = seq;
            }
            match race_cancel(
                cancel,
                self.storage.append_messages(&session_id, &initial_batch),
            )
            .await
            {
                Ok(()) => history.extend(request.messages.iter().cloned()),
                Err(CoreError::Cancelled) => {
                    return StepFlow::finish(
                        finish_cancelled(
                            &self.hooks,
                            event_sink,
                            session_id,
                            Vec::new(),
                            0,
                            total_usage,
                        )
                        .await,
                    );
                }
                Err(err) => {
                    return StepFlow::finish(
                        finish_failed(&self.hooks, event_sink, &session_id, total_usage, err).await,
                    );
                }
            }
        }

        let tool_definitions: Vec<ToolDefinition> =
            self.tools.iter().map(|tool| tool.definition()).collect();
        let scope = TraceScope {
            run_id: resolve_run_id(request.run_id.as_deref(), &session_id, turn_seq),
            session_id: session_id.clone(),
            turn_seq,
        };
        StepFlow::Continue(TurnState {
            session_id,
            total_usage,
            turn_messages: Vec::new(),
            steps_completed: 0,
            history,
            next_seq,
            tool_definitions,
            scope,
        })
    }

    /// 准备本步上下文并串行运行 `before_model` 钩子，同步观察钩子改写的模型名。
    pub(super) async fn prepare_model_request<F>(
        &self,
        request: &TurnRequest,
        state: &TurnState,
        step: &mut StepTrace,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StepFlow<ModelRequest>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let prepared = match race_cancel(
            cancel,
            self.context.prepare(ContextInput {
                session_id: state.session_id.clone(),
                system: request.system.clone(),
                history: state.history.clone(),
                tools: state.tool_definitions.clone(),
                max_context_tokens: request.max_context_tokens,
                max_output_tokens: request.max_tokens.map(u64::from),
            }),
        )
        .await
        {
            Ok(prepared) => prepared,
            Err(err) => {
                return StepFlow::finish(
                    self.abort_step_and_finish(state, step, err, event_sink)
                        .await,
                );
            }
        };

        let mut model_request = ModelRequest {
            model: request.model.clone(),
            system: prepared.system,
            messages: prepared.messages,
            tools: state.tool_definitions.clone(),
            max_tokens: request.max_tokens,
            temperature: request.temperature,
            stop_sequences: request.stop_sequences.clone(),
            reasoning: request.reasoning.clone(),
        };

        for hook in &self.hooks {
            if let Err(err) = race_cancel(
                cancel,
                hook.before_model(step.step_index, &mut model_request),
            )
            .await
            {
                return StepFlow::finish(
                    self.abort_step_and_finish(state, step, err, event_sink)
                        .await,
                );
            }
        }

        if !model_request.model.trim().is_empty() {
            step.observe_model(&model_request.model);
        }
        StepFlow::Continue(model_request)
    }

    /// 发起模型流式调用、逐事件累加并广播 `ModelStream`，完成后发出 `ModelCompleted`。
    pub(super) async fn stream_model_response<F>(
        &self,
        model_request: ModelRequest,
        state: &mut TurnState,
        step: &mut StepTrace,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StepFlow<ModelResponse>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        step.begin_model_call();
        let mut stream =
            match race_cancel(cancel, self.provider.stream(model_request, cancel.clone())).await {
                Ok(stream) => stream,
                Err(err) => {
                    step.finish_model_call();
                    return StepFlow::finish(
                        self.abort_step_and_finish(state, step, err, event_sink)
                            .await,
                    );
                }
            };

        let mut acc = ResponseAccumulator::new();
        loop {
            match race_cancel(
                cancel,
                NextStreamEvent {
                    stream: &mut stream,
                },
            )
            .await
            {
                Ok(Some(event)) => {
                    if let Err(err) = acc.push(&event) {
                        step.finish_model_call();
                        return StepFlow::finish(
                            self.abort_step_and_finish(state, step, err, event_sink)
                                .await,
                        );
                    }
                    step.observe_stream_event(&event);
                    emit_event(
                        &self.hooks,
                        event_sink,
                        AgentEvent::ModelStream {
                            session_id: state.session_id.clone(),
                            step_index: step.step_index,
                            event,
                        },
                    )
                    .await;
                }
                Ok(None) => break,
                Err(err) => {
                    step.finish_model_call();
                    return StepFlow::finish(
                        self.abort_step_and_finish(state, step, err, event_sink)
                            .await,
                    );
                }
            }
        }

        let response = match acc.finish() {
            Ok(response) => response,
            Err(err) => {
                step.finish_model_call();
                return StepFlow::finish(
                    self.abort_step_and_finish(state, step, err, event_sink)
                        .await,
                );
            }
        };

        let model_duration_ms = step.finish_model_call();
        state.total_usage = add_token_usage(state.total_usage, response.usage);
        step.observe_response(&response);
        emit_event(
            &self.hooks,
            event_sink,
            AgentEvent::ModelCompleted {
                session_id: state.session_id.clone(),
                step_index: step.step_index,
                response: response.clone(),
                model: step.model.clone(),
                first_token_ms: step.first_token_ms,
                model_duration_ms,
            },
        )
        .await;
        StepFlow::Continue(response)
    }

    /// 非 `ToolUse` 或无工具调用的终步收口：补齐未执行工具配对、落盘消息与 Trace 后发出 `RunFinished(Completed)`。
    pub(super) async fn finalize_terminal_step<F>(
        &self,
        mut state: TurnState,
        step: &StepTrace,
        response: &ModelResponse,
        assistant_message: Message,
        tool_uses: &[ToolUseSpec],
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        // 若非 ToolUse 停止原因（如 MaxTokens / PauseTurn）仍包含已闭合的 ToolUse 块，
        // 必须同步补齐配对的错误 ToolResult 一起原子落盘，避免后续轮次因孤立 ToolUse 触发 400。
        let step_messages = if tool_uses.is_empty() {
            vec![assistant_message]
        } else {
            let unmatched_results: Vec<ContentBlock> = tool_uses
                .iter()
                .map(|tool_use| ContentBlock::ToolResult {
                    tool_use_id: tool_use.id.clone(),
                    content: vec![ToolResultContent::Text(format!(
                        "工具调用因模型停止原因 {:?} 未执行",
                        response.stop_reason
                    ))],
                    is_error: true,
                })
                .collect();
            let tool_message = Message {
                role: Role::Tool,
                content: unmatched_results,
            };
            vec![assistant_message, tool_message]
        };

        let batch = make_stored_batch(&state.session_id, &mut state.next_seq, &step_messages);
        match self
            .storage
            .append_messages(&state.session_id, &batch)
            .await
        {
            Ok(()) => {}
            Err(CoreError::Cancelled) => {
                return state.finish_cancelled(&self.hooks, event_sink).await;
            }
            Err(err) => return state.finish_failed(&self.hooks, event_sink, err).await,
        }
        state.history.extend(step_messages.iter().cloned());
        state.turn_messages.extend(step_messages);
        state.steps_completed = state.steps_completed.saturating_add(1);

        let step_finished = match self.commit_step_trace(&state.scope, step).await {
            Ok(event) => event,
            Err(CoreError::Cancelled) => {
                return state.finish_cancelled(&self.hooks, event_sink).await;
            }
            Err(err) => return state.finish_failed(&self.hooks, event_sink, err).await,
        };
        emit_event(&self.hooks, event_sink, step_finished).await;
        state.finish_completed(&self.hooks, event_sink).await
    }

    async fn abort_step_and_finish<F>(
        &self,
        state: &TurnState,
        step: &StepTrace,
        err: CoreError,
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        match err {
            CoreError::Cancelled => {
                self.record_aborted_step(&state.scope, step, None).await;
                finish_cancelled(
                    &self.hooks,
                    event_sink,
                    state.session_id.clone(),
                    state.turn_messages.clone(),
                    state.steps_completed,
                    state.total_usage,
                )
                .await
            }
            err => {
                self.record_aborted_step(&state.scope, step, Some(&err))
                    .await;
                state.finish_failed(&self.hooks, event_sink, err).await
            }
        }
    }
}
