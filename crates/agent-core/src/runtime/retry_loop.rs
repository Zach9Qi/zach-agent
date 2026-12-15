//! 单步模型流式消费、Attempt 隔离与单层退避重试循环（ADR-0034 第 3 节）。

use std::time::Duration;

use crate::accumulator::ResponseAccumulator;
use crate::error::CoreError;
use crate::ir::{AgentEvent, ModelRequest, ModelResponse, ModelStreamEvent, RetryResolution};
use crate::retry::RetryDecision;
use crate::run_control::RunControlToken;

use super::AgentRuntime;
use super::defaults::add_token_usage;
use super::futures::{NextStreamEvent, race_cancel, race_retry_wait};
use super::step::{StreamOutcome, TurnState, emit_event};
use super::trace::StepTrace;

enum SingleAttemptResult {
    Completed {
        response: ModelResponse,
        had_partial_output: bool,
    },
    Failed {
        err: CoreError,
        had_partial_output: bool,
    },
}

impl AgentRuntime {
    /// 驱动单步内的一次或多次模型调用尝试：
    /// - 瞬态传输或限流过载按 `RetryPolicy` 退避重试，重连前调用 `provider.reset_transport()`；
    /// - 中途已吐出残缺文本/思考时隔离失败 `Attempt`（不写 `messages`、不调度工具），通过 `StepRetryScheduled { reset_draft: true }` 通知清理草稿；
    /// - 禁止模型自动降级，始终沿用同一 `model_request`；
    /// - 未输出实质内容前的超窗错误上抛 `PreOutputOverflow` 交由既有超窗压缩恢复链路处理。
    pub(super) async fn stream_model_response_or_overflow<F>(
        &self,
        model_request: ModelRequest,
        state: &mut TurnState,
        step: &mut StepTrace,
        control: &RunControlToken,
        event_sink: &mut F,
    ) -> StreamOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let mut retries_used: u32 = 0;
        loop {
            let _attempt_index = step.begin_attempt(&model_request.model);
            match self
                .run_single_model_attempt(&model_request, state, step, control, event_sink)
                .await
            {
                SingleAttemptResult::Completed {
                    response,
                    had_partial_output,
                } => {
                    return self
                        .finalize_successful_attempt(
                            response,
                            had_partial_output,
                            state,
                            step,
                            event_sink,
                        )
                        .await;
                }
                SingleAttemptResult::Failed {
                    err,
                    had_partial_output,
                } => {
                    if matches!(err, CoreError::Cancelled) || control.is_cancelled() {
                        step.finish_attempt_cancelled(had_partial_output);
                        return StreamOutcome::Finished(Box::new(
                            self.abort_step_and_finish(
                                state,
                                step,
                                CoreError::Cancelled,
                                event_sink,
                            )
                            .await,
                        ));
                    }

                    if !had_partial_output && err.is_context_window_exceeded() {
                        let _ = step.finish_attempt_failed(&err, false);
                        return StreamOutcome::PreOutputOverflow(err);
                    }

                    let failed_record = step.finish_attempt_failed(&err, had_partial_output);
                    if let CoreError::Provider {
                        ref code,
                        ref message,
                        recovery,
                        retry_after_ms,
                        ..
                    } = err
                    {
                        emit_event(
                            &self.hooks,
                            event_sink,
                            AgentEvent::StepAttemptFailed {
                                session_id: state.session_id.clone(),
                                step_index: step.step_index,
                                attempt_index: failed_record.attempt_index,
                                model: failed_record.model.clone(),
                                recovery,
                                error_code: code.clone(),
                                error_message: message.clone(),
                                retry_after_ms,
                                had_partial_output,
                                duration_ms: failed_record.duration_ms,
                                first_token_ms: failed_record.first_token_ms,
                            },
                        )
                        .await;
                    }

                    match self.retry_policy.decide(&err, retries_used) {
                        RetryDecision::Retry {
                            delay_ms,
                            recovery,
                            reason,
                        } => {
                            let next_attempt_index = step.peek_next_attempt_index();
                            let max_attempts = next_attempt_index.saturating_add(
                                self.retry_policy.max_retries.saturating_sub(retries_used),
                            );
                            let wait_guard = control.begin_retry_wait();
                            emit_event(
                                &self.hooks,
                                event_sink,
                                AgentEvent::StepRetryScheduled {
                                    session_id: state.session_id.clone(),
                                    step_index: step.step_index,
                                    attempt_index: next_attempt_index,
                                    max_attempts,
                                    delay_ms,
                                    reason,
                                    recovery,
                                    reset_draft: had_partial_output,
                                },
                            )
                            .await;

                            let resolution = race_retry_wait(
                                control,
                                &wait_guard,
                                self.retry_sleeper.sleep(Duration::from_millis(delay_ms)),
                            )
                            .await;
                            drop(wait_guard);

                            emit_event(
                                &self.hooks,
                                event_sink,
                                AgentEvent::StepRetryResolved {
                                    session_id: state.session_id.clone(),
                                    step_index: step.step_index,
                                    attempt_index: next_attempt_index,
                                    resolution,
                                },
                            )
                            .await;

                            match resolution {
                                RetryResolution::Cancelled => {
                                    return StreamOutcome::Finished(Box::new(
                                        self.abort_step_and_finish(
                                            state,
                                            step,
                                            CoreError::Cancelled,
                                            event_sink,
                                        )
                                        .await,
                                    ));
                                }
                                RetryResolution::Triggered | RetryResolution::SkippedWait => {
                                    self.provider.reset_transport();
                                    retries_used = retries_used.saturating_add(1);
                                }
                            }
                        }
                        RetryDecision::Abort(final_err) => {
                            return StreamOutcome::Finished(Box::new(
                                self.abort_step_and_finish(state, step, final_err, event_sink)
                                    .await,
                            ));
                        }
                    }
                }
            }
        }
    }

    async fn run_single_model_attempt<F>(
        &self,
        model_request: &ModelRequest,
        state: &TurnState,
        step: &mut StepTrace,
        control: &RunControlToken,
        event_sink: &mut F,
    ) -> SingleAttemptResult
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let cancel = control.cancel_token();
        let mut stream = match race_cancel(
            cancel,
            self.provider.stream(model_request.clone(), cancel.clone()),
        )
        .await
        {
            Ok(stream) => stream,
            Err(err) => {
                return SingleAttemptResult::Failed {
                    err,
                    had_partial_output: false,
                };
            }
        };

        let mut acc = ResponseAccumulator::new();
        let mut had_partial_output = false;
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
                        return SingleAttemptResult::Failed {
                            err,
                            had_partial_output,
                        };
                    }
                    if matches!(
                        event,
                        ModelStreamEvent::BlockStart { .. } | ModelStreamEvent::BlockDelta { .. }
                    ) {
                        had_partial_output = true;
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
                    return SingleAttemptResult::Failed {
                        err,
                        had_partial_output,
                    };
                }
            }
        }

        match acc.finish() {
            Ok(response) => SingleAttemptResult::Completed {
                response,
                had_partial_output,
            },
            Err(err) => SingleAttemptResult::Failed {
                err,
                had_partial_output,
            },
        }
    }

    async fn finalize_successful_attempt<F>(
        &self,
        response: ModelResponse,
        had_partial_output: bool,
        state: &mut TurnState,
        step: &mut StepTrace,
        event_sink: &mut F,
    ) -> StreamOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let model_duration_ms = step.finish_attempt_success(&response, had_partial_output);
        state.total_usage = add_token_usage(state.total_usage, response.usage);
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
}
