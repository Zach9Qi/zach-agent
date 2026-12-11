//! 单轮状态初始化、模型请求准备、流式响应消费与终步收口。

use crate::accumulator::ResponseAccumulator;
use crate::cancel::CancelToken;
use crate::compaction::CompactionTriggerKind;
use crate::error::CoreError;
use crate::ir::{
    AgentEvent, ContentBlock, Message, ModelRequest, ModelResponse, ModelStreamEvent, Role,
    RunResult, TokenUsage, ToolDefinition, ToolResultContent,
};
use crate::spi::{ContextInput, PreparedContext};

use super::AgentRuntime;
use super::TurnRequest;
use super::compaction::{CompactionExecutionOutcome, build_compaction_request};
use super::defaults::{
    add_token_usage, last_user_seq, last_user_stored, make_stored_batch, now_unix_ms,
    resolve_run_id, validate_turn_request,
};
use super::futures::{NextStreamEvent, race_cancel};
pub(super) use super::state::{StepFlow, TurnState, emit_event};
use super::state::{finish_cancelled, finish_failed};
use super::tool_dispatch::ToolUseSpec;
use super::trace::{StepTrace, TraceScope};

/// 模型流式阶段结果：成功响应、可做同步 Path-1 恢复的流前超窗错误，或已中止终态。
pub(super) enum StreamOutcome {
    Completed(ModelResponse),
    PreOutputOverflow(CoreError),
    Finished(Box<Result<RunResult, CoreError>>),
}

impl AgentRuntime {
    async fn abort_before_state<F>(
        &self,
        session_id: String,
        err: CoreError,
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let total_usage = TokenUsage::default();
        if matches!(err, CoreError::Cancelled) {
            finish_cancelled(
                &self.hooks,
                event_sink,
                session_id,
                Vec::new(),
                0,
                total_usage,
                now_unix_ms(),
            )
            .await
        } else {
            finish_failed(
                &self.hooks,
                event_sink,
                &session_id,
                total_usage,
                now_unix_ms(),
                err,
            )
            .await
        }
    }

    async fn load_session_bootstrap(
        &self,
        request: &TurnRequest,
        cancel: &CancelToken,
    ) -> Result<
        (
            Vec<crate::records::StoredMessage>,
            Option<crate::compaction::CompactionRecord>,
        ),
        CoreError,
    > {
        validate_turn_request(request)?;
        if cancel.is_cancelled() {
            return Err(CoreError::Cancelled);
        }
        let mut loaded =
            race_cancel(cancel, self.storage.load_messages(&request.session_id)).await?;
        loaded.sort_by_key(|m| m.seq);
        let compactions =
            race_cancel(cancel, self.storage.load_compactions(&request.session_id)).await?;
        Ok((loaded, compactions.into_iter().last()))
    }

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
        emit_event(
            &self.hooks,
            event_sink,
            AgentEvent::RunStarted {
                session_id: session_id.clone(),
            },
        )
        .await;

        let (mut history, latest_compaction) =
            match self.load_session_bootstrap(request, cancel).await {
                Ok(data) => data,
                Err(err) => {
                    return StepFlow::finish(
                        self.abort_before_state(session_id, err, event_sink).await,
                    );
                }
            };

        let mut next_seq = history.last().map_or(0, |m| m.seq.saturating_add(1));
        let mut turn_seq = last_user_seq(&history).unwrap_or(0);

        if !request.messages.is_empty() {
            let initial_batch = make_stored_batch(&session_id, &mut next_seq, &request.messages);
            if let Some(seq) = last_user_seq(&initial_batch) {
                turn_seq = seq;
            }
            if let Err(err) = race_cancel(
                cancel,
                self.storage.append_messages(&session_id, &initial_batch),
            )
            .await
            {
                return StepFlow::finish(
                    self.abort_before_state(session_id, err, event_sink).await,
                );
            }
            let persisted_user = last_user_stored(&initial_batch).cloned();
            history.extend(initial_batch);
            if let Some(user) = persisted_user {
                emit_event(
                    &self.hooks,
                    event_sink,
                    AgentEvent::UserMessagePersisted {
                        session_id: session_id.clone(),
                        message_id: user.id,
                        turn_seq: user.seq,
                        created_at_ms: user.created_at_ms,
                    },
                )
                .await;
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
            total_usage: TokenUsage::default(),
            turn_messages: Vec::new(),
            steps_completed: 0,
            history,
            next_seq,
            tool_definitions,
            scope,
            last_trace_persisted_at_ms: None,
            last_assistant_msg_persisted_at_ms: None,
            latest_compaction,
            last_usage: request.initial_last_usage,
            consecutive_compaction_failures: 0,
            awaiting_overflow_retry: false,
        })
    }

    async fn prepare_context_with_status<F>(
        &self,
        request: &TurnRequest,
        state: &mut TurnState,
        step: &StepTrace,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StepFlow<PreparedContext>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let input = ContextInput {
            session_id: state.session_id.clone(),
            protocol: self.provider.protocol(),
            model: request.model.clone(),
            system: request.system.clone(),
            history: state.history.clone(),
            tools: state.tool_definitions.clone(),
            latest_compaction: state.latest_compaction.clone(),
            last_usage: state.last_usage,
            max_context_tokens: request.max_context_tokens,
            max_output_tokens: request.max_tokens.map(u64::from),
            auto_compact_enabled: request.auto_compact_enabled,
            auto_compact_threshold_percent: request.auto_compact_threshold_percent,
        };
        let prepared = match race_cancel(cancel, self.context.prepare(input)).await {
            Ok(prepared) => prepared,
            Err(err) => {
                return StepFlow::finish(
                    self.abort_step_and_finish(state, step, err, event_sink)
                        .await,
                );
            }
        };
        emit_event(
            &self.hooks,
            event_sink,
            AgentEvent::ContextStatusUpdated {
                session_id: state.session_id.clone(),
                step_index: step.step_index,
                telemetry: prepared.telemetry,
            },
        )
        .await;
        StepFlow::Continue(prepared)
    }

    /// 准备本步上下文、按水位触发步前自动压缩并串行运行 `before_model` 钩子。
    pub(super) async fn prepare_model_request<F>(
        &self,
        request: &TurnRequest,
        state: &mut TurnState,
        step: &mut StepTrace,
        allow_auto_compact: bool,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StepFlow<ModelRequest>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let mut prepared = match self
            .prepare_context_with_status(request, state, step, cancel, event_sink)
            .await
        {
            StepFlow::Continue(prepared) => prepared,
            StepFlow::Finish(terminal) => return StepFlow::Finish(terminal),
        };

        if allow_auto_compact
            && prepared.telemetry.compaction_recommended
            && state.consecutive_compaction_failures < 2
        {
            let compact_req = build_compaction_request(
                request,
                state,
                self.provider.protocol(),
                CompactionTriggerKind::Auto,
            );
            match self.compact(compact_req, cancel, event_sink).await {
                Ok(CompactionExecutionOutcome::Compacted(record)) => {
                    state.apply_compacted_record(*record);
                    prepared = match self
                        .prepare_context_with_status(request, state, step, cancel, event_sink)
                        .await
                    {
                        StepFlow::Continue(updated) => updated,
                        StepFlow::Finish(terminal) => return StepFlow::Finish(terminal),
                    };
                }
                Ok(CompactionExecutionOutcome::NoChange) => {}
                Err(CoreError::Cancelled) => {
                    return StepFlow::finish(
                        self.abort_step_and_finish(state, step, CoreError::Cancelled, event_sink)
                            .await,
                    );
                }
                Err(_) if cancel.is_cancelled() => {
                    return StepFlow::finish(
                        self.abort_step_and_finish(state, step, CoreError::Cancelled, event_sink)
                            .await,
                    );
                }
                Err(_) => {
                    state.consecutive_compaction_failures =
                        state.consecutive_compaction_failures.saturating_add(1);
                }
            }
        }

        step.observe_context(
            prepared.telemetry.applied_hard_truncate,
            state.latest_compaction.as_ref().map(|c| c.id.as_str()),
        );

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
            step.observe_request_model(&model_request.model);
        }
        StepFlow::Continue(model_request)
    }

    /// 发起模型流式调用并在未发出实质块输出前捕获可恢复超窗错误；其余路径完成事件累加或中止收口。
    pub(super) async fn stream_model_response_or_overflow<F>(
        &self,
        model_request: ModelRequest,
        state: &mut TurnState,
        step: &mut StepTrace,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StreamOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        step.begin_model_call();
        let mut stream =
            match race_cancel(cancel, self.provider.stream(model_request, cancel.clone())).await {
                Ok(stream) => stream,
                Err(err) => {
                    step.finish_model_call();
                    return self
                        .classify_stream_error(err, false, state, step, cancel, event_sink)
                        .await;
                }
            };

        let mut acc = ResponseAccumulator::new();
        let mut emitted_block_output = false;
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
                        return self
                            .classify_stream_error(
                                err,
                                emitted_block_output,
                                state,
                                step,
                                cancel,
                                event_sink,
                            )
                            .await;
                    }
                    if matches!(
                        event,
                        ModelStreamEvent::BlockStart { .. } | ModelStreamEvent::BlockDelta { .. }
                    ) {
                        emitted_block_output = true;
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
                    return self
                        .classify_stream_error(
                            err,
                            emitted_block_output,
                            state,
                            step,
                            cancel,
                            event_sink,
                        )
                        .await;
                }
            }
        }

        let response = match acc.finish() {
            Ok(response) => response,
            Err(err) => {
                step.finish_model_call();
                return self
                    .classify_stream_error(
                        err,
                        emitted_block_output,
                        state,
                        step,
                        cancel,
                        event_sink,
                    )
                    .await;
            }
        };

        let model_duration_ms = step.finish_model_call();
        state.total_usage = add_token_usage(state.total_usage, response.usage);
        step.observe_response(&response);
        let cost_micro_usd = self.cost_calculator.as_deref().and_then(|calc| {
            calc.calculate_cost_micro_usd(
                step.request_model(),
                step.model.as_deref(),
                &response.usage,
            )
        });
        step.observe_cost(cost_micro_usd);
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
                cost_micro_usd,
            },
        )
        .await;
        StreamOutcome::Completed(response)
    }

    async fn classify_stream_error<F>(
        &self,
        err: CoreError,
        emitted_block_output: bool,
        state: &mut TurnState,
        step: &StepTrace,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StreamOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        if !emitted_block_output && !cancel.is_cancelled() && err.is_context_window_exceeded() {
            return StreamOutcome::PreOutputOverflow(err);
        }
        StreamOutcome::Finished(Box::new(
            self.abort_step_and_finish(state, step, err, event_sink)
                .await,
        ))
    }

    /// 非 `ToolUse` 或无工具调用的终步收口：补齐未执行工具配对、落盘消息与 Trace 后发出 `RunFinished(Completed)`。
    pub(super) async fn finalize_terminal_step<F>(
        &self,
        mut state: TurnState,
        step: &mut StepTrace,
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
        let assistant_seq = match self
            .storage
            .append_messages(&state.session_id, &batch)
            .await
        {
            Ok(()) => {
                let seq = state.record_assistant_persisted(&batch);
                step.set_context_through_seq(seq);
                seq
            }
            Err(CoreError::Cancelled) => {
                return state
                    .finish_cancelled(&*self.storage, &self.hooks, event_sink)
                    .await;
            }
            Err(err) => {
                return state
                    .finish_failed(&*self.storage, &self.hooks, event_sink, err)
                    .await;
            }
        };
        state.history.extend(batch);
        state.turn_messages.extend(step_messages);
        state.steps_completed = state.steps_completed.saturating_add(1);
        state.update_last_usage_after_step(step.context_hard_truncated, step.usage, assistant_seq);

        let step_finished = match self.commit_step_trace(&state.scope, step).await {
            Ok((event, trace_ts)) => {
                state.record_trace_persisted(trace_ts);
                event
            }
            Err(CoreError::Cancelled) => {
                return state
                    .finish_cancelled(&*self.storage, &self.hooks, event_sink)
                    .await;
            }
            Err(err) => {
                return state
                    .finish_failed(&*self.storage, &self.hooks, event_sink, err)
                    .await;
            }
        };
        emit_event(&self.hooks, event_sink, step_finished).await;
        state
            .finish_completed(&*self.storage, &self.hooks, event_sink)
            .await
    }

    pub(super) async fn abort_step_and_finish<F>(
        &self,
        state: &mut TurnState,
        step: &StepTrace,
        err: CoreError,
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        match err {
            CoreError::Cancelled => {
                if let Some(ts) = self.record_aborted_step(&state.scope, step, None).await {
                    state.record_trace_persisted(ts);
                }
                state
                    .finish_cancelled(&*self.storage, &self.hooks, event_sink)
                    .await
            }
            err => {
                if let Some(ts) = self
                    .record_aborted_step(&state.scope, step, Some(&err))
                    .await
                {
                    state.record_trace_persisted(ts);
                }
                state
                    .finish_failed(&*self.storage, &self.hooks, event_sink, err)
                    .await
            }
        }
    }
}
