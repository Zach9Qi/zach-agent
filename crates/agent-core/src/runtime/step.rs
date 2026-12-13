//! 模型请求准备、流式响应消费与终步收口。

use crate::accumulator::ResponseAccumulator;
use crate::cancel::CancelToken;
use crate::compaction::{CompactionTriggerKind, compute_context_fingerprint};
use crate::error::CoreError;
use crate::ir::{
    AgentEvent, ContentBlock, Message, ModelRequest, ModelResponse, ModelStreamEvent, Role,
    RunResult, ToolDefinition, ToolResultContent,
};
use crate::spi::{ContextInput, PostModelContextInput, PreparedContext};

use super::AgentRuntime;
use super::TurnRequest;
use super::compaction::TurnCompactionOutcome;
use super::defaults::{add_token_usage, make_stored_batch};
use super::futures::{NextStreamEvent, race_cancel};
pub(super) use super::state::{StepFlow, TurnState, emit_event};
use super::tool_dispatch::ToolUseSpec;
use super::tool_image_ext::{downgrade_request_images_for_fallback, request_contains_images};
use super::trace::StepTrace;

/// 经 `before_model` 钩子生效后的轻量调用元数据（不含已水化大图消息），供步末精确遥测复用。
pub(super) struct EffectiveModelCall {
    pub(super) model: String,
    pub(super) system: Option<String>,
    pub(super) tools: Vec<ToolDefinition>,
    pub(super) max_output_tokens: Option<u64>,
}

/// 准备完成的模型请求及其轻量生效元数据。
pub(super) struct PreparedModelCall {
    pub(super) model_request: ModelRequest,
    pub(super) effective: EffectiveModelCall,
}

/// 单步模型调用成功响应与对应生效调用元数据。
pub(super) struct CompletedModelStep {
    pub(super) response: ModelResponse,
    pub(super) effective: EffectiveModelCall,
}

/// 模型流式阶段结果：成功响应、可做同步 Path-1 恢复的流前超窗/拒图错误，或已中止终态。
pub(super) enum StreamOutcome {
    Completed(ModelResponse),
    PreOutputOverflow(CoreError),
    PreOutputImageRejected(CoreError),
    Finished(Box<Result<RunResult, CoreError>>),
}

impl AgentRuntime {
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
            window_tokens_known: request.window_tokens_known,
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
    ) -> StepFlow<PreparedModelCall>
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
            match self
                .run_turn_compaction(
                    request,
                    state,
                    CompactionTriggerKind::Auto,
                    cancel,
                    event_sink,
                )
                .await
            {
                TurnCompactionOutcome::Compacted => {
                    prepared = match self
                        .prepare_context_with_status(request, state, step, cancel, event_sink)
                        .await
                    {
                        StepFlow::Continue(updated) => updated,
                        StepFlow::Finish(terminal) => return StepFlow::Finish(terminal),
                    };
                }
                TurnCompactionOutcome::NoChange => {}
                TurnCompactionOutcome::Cancelled => {
                    return StepFlow::finish(
                        self.abort_step_and_finish(state, step, CoreError::Cancelled, event_sink)
                            .await,
                    );
                }
                TurnCompactionOutcome::Failed(_) => {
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

        if let Some(ref reason) = state.image_fallback_reason {
            downgrade_request_images_for_fallback(&mut model_request.messages, reason);
        }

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

        if let Some(ref reason) = state.image_fallback_reason {
            downgrade_request_images_for_fallback(&mut model_request.messages, reason);
        }

        if !model_request.model.trim().is_empty() {
            step.observe_request_model(&model_request.model);
        }
        step.observe_context_fingerprint(compute_context_fingerprint(
            self.provider.protocol(),
            model_request.system.as_deref(),
            &model_request.tools,
        ));
        let effective = EffectiveModelCall {
            model: model_request.model.clone(),
            system: model_request.system.clone(),
            tools: model_request.tools.clone(),
            max_output_tokens: model_request.max_tokens.map(u64::from),
        };
        StepFlow::Continue(PreparedModelCall {
            model_request,
            effective,
        })
    }

    /// 在单步模型调用正常返回权威用量后，按需同步推导并补发步末精确 `ContextStatusUpdated`（T-128）。
    pub(super) async fn emit_post_model_context_status<F>(
        &self,
        request: &TurnRequest,
        state: &TurnState,
        step: &StepTrace,
        effective: EffectiveModelCall,
        assistant_message: &Message,
        event_sink: &mut F,
    ) where
        F: FnMut(&AgentEvent) + Send,
    {
        if step.context_hard_truncated || step.usage.input_tokens == 0 {
            return;
        }
        let input = PostModelContextInput {
            session_id: state.session_id.clone(),
            protocol: self.provider.protocol(),
            model: effective.model,
            system: effective.system,
            history: state.history.clone(),
            tools: effective.tools,
            latest_compaction: state.latest_compaction.clone(),
            assistant_message: assistant_message.clone(),
            usage: step.usage,
            max_context_tokens: request.max_context_tokens,
            window_tokens_known: request.window_tokens_known,
            max_output_tokens: effective.max_output_tokens,
            auto_compact_enabled: request.auto_compact_enabled,
            auto_compact_threshold_percent: request.auto_compact_threshold_percent,
        };
        if let Some(telemetry) = self.context.observe_step_usage(input) {
            emit_event(
                &self.hooks,
                event_sink,
                AgentEvent::ContextStatusUpdated {
                    session_id: state.session_id.clone(),
                    step_index: step.step_index,
                    telemetry,
                },
            )
            .await;
        }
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
        let request_had_images = request_contains_images(&model_request);
        let mut stream =
            match race_cancel(cancel, self.provider.stream(model_request, cancel.clone())).await {
                Ok(stream) => stream,
                Err(err) => {
                    step.finish_model_call();
                    return self
                        .classify_stream_error(
                            err,
                            false,
                            request_had_images,
                            state,
                            step,
                            cancel,
                            event_sink,
                        )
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
                                request_had_images,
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
                            request_had_images,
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
                        request_had_images,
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

    #[allow(clippy::too_many_arguments)]
    async fn classify_stream_error<F>(
        &self,
        err: CoreError,
        emitted_block_output: bool,
        request_had_images: bool,
        state: &mut TurnState,
        step: &StepTrace,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StreamOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        if !emitted_block_output && !cancel.is_cancelled() {
            if err.is_context_window_exceeded() {
                return StreamOutcome::PreOutputOverflow(err);
            }
            if request_had_images && (err.is_image_input_rejected() || err.is_payload_too_large()) {
                return StreamOutcome::PreOutputImageRejected(err);
            }
        }
        StreamOutcome::Finished(Box::new(
            self.abort_step_and_finish(state, step, err, event_sink)
                .await,
        ))
    }

    /// 非 `ToolUse` 或无工具调用的终步收口：补齐未执行工具配对、落盘消息与 Trace 后发出 `RunFinished(Completed)`。
    pub(super) async fn finalize_terminal_step<F>(
        &self,
        state: &mut TurnState,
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
