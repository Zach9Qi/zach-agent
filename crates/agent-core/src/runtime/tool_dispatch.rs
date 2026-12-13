//! 串行工具调用调度、流式进度驱动、后置 Hook 评估与取消/错误配对落盘。

use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde_json::Value;

use crate::cancel::CancelToken;
use crate::error::CoreError;
use crate::ir::{
    AgentEvent, ContentBlock, Message, Role, RunResult, ToolOutput, ToolResultContent,
};
use crate::spi::{BeforeToolCall, ProgressQueue, Tool, ToolCallContext, ToolProgress};

use super::AgentRuntime;
use super::defaults::make_stored_batch;
use super::futures::{DriveOutcome, DriveStep, ToolDrive, race_cancel};
use super::step::{StepFlow, TurnState, emit_event};
use super::tool_approval::{ApprovalGateOutcome, evaluate_before_tool};
use super::trace::{StepTrace, duration_to_ms};

pub(super) struct ToolUseSpec {
    pub(super) id: String,
    pub(super) name: String,
    pub(super) input: Value,
}

pub(super) struct ToolStepCtx<'a, F> {
    pub(super) step: &'a mut StepTrace,
    pub(super) tool_result_blocks: &'a mut Vec<ContentBlock>,
    pub(super) tool_message_seq: u64,
    pub(super) cancel: &'a CancelToken,
    pub(super) event_sink: &'a mut F,
}

const TOOL_CANCELLED_TEXT: &str = "工具调用因取消而中止";

pub(super) fn extract_tool_uses(blocks: &[ContentBlock]) -> Vec<ToolUseSpec> {
    blocks
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, name, input } => Some(ToolUseSpec {
                id: id.clone(),
                name: name.clone(),
                input: input.clone(),
            }),
            _ => None,
        })
        .collect()
}

pub(super) fn cancelled_tool_output() -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(TOOL_CANCELLED_TEXT.into())],
        is_error: true,
        display_text: None,
    }
}

pub(super) fn error_tool_output(err: &CoreError) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(err.to_string())],
        is_error: true,
        display_text: None,
    }
}

pub(super) fn tool_result_block(tool_use_id: String, output: ToolOutput) -> ContentBlock {
    ContentBlock::ToolResult {
        tool_use_id,
        content: output.content,
        is_error: output.is_error,
    }
}

enum SingleToolOutcome {
    Done,
    Cancelled,
    Failed(CoreError),
}

impl AgentRuntime {
    /// 串行执行本步全部工具调用，在步末原子落盘 `[Assistant(ToolUse×N), Tool(ToolResult×N)]`。
    /// 返回 `StepFlow::Continue(())` 表示进入下一步，返回 `StepFlow::Finish(terminal)` 表示本轮已终态收口。
    pub(super) async fn execute_tool_step<F>(
        &self,
        state: &mut TurnState,
        step: &mut StepTrace,
        assistant_message: Message,
        tool_uses: &[ToolUseSpec],
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> StepFlow<()>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let mut tool_result_blocks: Vec<ContentBlock> = Vec::with_capacity(tool_uses.len());
        let mut cancelled_in_tools = false;

        let tool_message_seq = state.next_seq.saturating_add(1);
        for tool_use in tool_uses {
            if cancel.is_cancelled() {
                cancelled_in_tools = true;
                break;
            }
            let outcome = {
                let mut ctx = ToolStepCtx {
                    step,
                    tool_result_blocks: &mut tool_result_blocks,
                    tool_message_seq,
                    cancel,
                    event_sink,
                };
                self.dispatch_single_tool(&state.session_id, &mut ctx, tool_use)
                    .await
            };
            match outcome {
                SingleToolOutcome::Done => {}
                SingleToolOutcome::Cancelled => {
                    cancelled_in_tools = true;
                    break;
                }
                SingleToolOutcome::Failed(err) => {
                    if let Some(ts) = self
                        .persist_partial_on_error(
                            &state.session_id,
                            &mut state.next_seq,
                            &assistant_message,
                            tool_uses,
                            &mut tool_result_blocks,
                            &err,
                        )
                        .await
                    {
                        state.last_assistant_msg_persisted_at_ms = Some(ts);
                    }
                    if let Some(ts) = self
                        .record_aborted_step(&state.scope, step, Some(&err))
                        .await
                    {
                        state.record_trace_persisted(ts);
                    }
                    return StepFlow::finish(
                        state
                            .finish_failed(&*self.storage, &self.hooks, event_sink, err)
                            .await,
                    );
                }
            }
        }

        if cancelled_in_tools || cancel.is_cancelled() {
            return StepFlow::finish(
                self.finalize_cancelled_tool_step(
                    state,
                    step,
                    assistant_message,
                    tool_uses,
                    tool_result_blocks,
                    event_sink,
                )
                .await,
            );
        }

        self.commit_tool_step(
            state,
            step,
            assistant_message,
            tool_result_blocks,
            event_sink,
        )
        .await
    }

    async fn dispatch_single_tool<F>(
        &self,
        session_id: &str,
        ctx: &mut ToolStepCtx<'_, F>,
        tool_use: &ToolUseSpec,
    ) -> SingleToolOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let call = ToolCallContext {
            session_id: session_id.to_owned(),
            step_index: ctx.step.step_index,
            tool_use_id: tool_use.id.clone(),
            tool_name: tool_use.name.clone(),
            arguments: tool_use.input.clone(),
        };

        emit_event(
            &self.hooks,
            ctx.event_sink,
            AgentEvent::ToolCallStarted {
                session_id: session_id.to_owned(),
                step_index: ctx.step.step_index,
                tool_use_id: call.tool_use_id.clone(),
                tool_name: call.tool_name.clone(),
                arguments: call.arguments.clone(),
            },
        )
        .await;

        let Some(tool) = self
            .tools
            .iter()
            .find(|candidate| candidate.definition().name == call.tool_name)
        else {
            let output = ToolOutput {
                content: vec![ToolResultContent::Text(format!(
                    "未注册的工具: {}",
                    call.tool_name
                ))],
                is_error: true,
                display_text: None,
            };
            self.finish_skipped_tool(ctx, &call, output).await;
            return SingleToolOutcome::Done;
        };

        let before_call = BeforeToolCall {
            session_id,
            step_index: ctx.step.step_index,
            tool_use_id: &call.tool_use_id,
            tool_name: &call.tool_name,
            capability: tool.capability(),
            paths: tool.extract_paths(&call.arguments),
            command: tool.extract_command(&call.arguments),
            arguments: &call.arguments,
        };
        let hook_decision = match evaluate_before_tool(&self.hooks, &before_call, ctx.cancel).await
        {
            Ok(decision) => decision,
            Err(CoreError::Cancelled) => {
                ctx.step
                    .record_cancelled_tool(&call, cancelled_tool_output(), 0);
                return SingleToolOutcome::Cancelled;
            }
            Err(err) => {
                ctx.step.record_tool(&call, error_tool_output(&err), 0);
                return SingleToolOutcome::Failed(err);
            }
        };

        match self
            .resolve_before_tool_decision(ctx, &call, hook_decision)
            .await
        {
            ApprovalGateOutcome::Allow => {}
            ApprovalGateOutcome::Denied => return SingleToolOutcome::Done,
            ApprovalGateOutcome::Cancelled => return SingleToolOutcome::Cancelled,
            ApprovalGateOutcome::Failed(err) => return SingleToolOutcome::Failed(err),
        }

        let (driven, exec_ms) = self
            .drive_tool_execution(tool, &call, ctx.cancel, ctx.event_sink)
            .await;
        let output = match driven {
            DriveOutcome::Finished(Ok(output)) => output,
            DriveOutcome::Finished(Err(CoreError::Cancelled))
            | DriveOutcome::Cancelled(None | Some(Err(CoreError::Cancelled))) => {
                ctx.step
                    .record_cancelled_tool(&call, cancelled_tool_output(), exec_ms);
                return SingleToolOutcome::Cancelled;
            }
            DriveOutcome::Cancelled(Some(saved)) => {
                // 工具已返回、排空阶段被取消：先外置/降级任意 Base64 图片再保留真实结果，绝不向持久化/事件放行裸 Base64。
                let output = match saved {
                    Ok(raw) => {
                        self.externalize_tool_output(
                            &call.session_id,
                            &call.tool_name,
                            ctx.tool_message_seq,
                            raw,
                        )
                        .await
                    }
                    Err(err) => error_tool_output(&err),
                };
                ctx.step
                    .record_cancelled_tool(&call, output.clone(), exec_ms);
                ctx.tool_result_blocks
                    .push(tool_result_block(call.tool_use_id, output));
                return SingleToolOutcome::Cancelled;
            }
            DriveOutcome::Finished(Err(err)) => {
                ctx.step
                    .record_tool(&call, error_tool_output(&err), exec_ms);
                return SingleToolOutcome::Failed(err);
            }
        };

        self.run_after_tool_hooks(ctx, &call, output, exec_ms).await
    }

    async fn drive_tool_execution<F>(
        &self,
        tool: &Arc<dyn Tool>,
        call: &ToolCallContext,
        cancel: &CancelToken,
        event_sink: &mut F,
    ) -> (DriveOutcome, u64)
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let exec_started = Instant::now();
        let queue = Arc::new(Mutex::new(ProgressQueue::default()));
        let mut drive = ToolDrive::new(
            cancel,
            Arc::clone(&queue),
            tool.execute(
                call.clone(),
                cancel.clone(),
                ToolProgress::from_queue(Arc::clone(&queue)),
            ),
        );
        let driven = 'drive: loop {
            match std::future::poll_fn(|cx| drive.poll_step(cx)).await {
                DriveStep::Deltas(batch) => {
                    for delta in batch {
                        // 每条增量发出前复查取消，批量中途取消即停发（ADR-0015 第 2 节）。
                        if cancel.is_cancelled() {
                            break 'drive drive.abort();
                        }
                        emit_event(
                            &self.hooks,
                            event_sink,
                            AgentEvent::ToolOutputDelta {
                                session_id: call.session_id.clone(),
                                step_index: call.step_index,
                                tool_use_id: call.tool_use_id.clone(),
                                channel: delta.channel,
                                text: delta.text,
                            },
                        )
                        .await;
                    }
                }
                DriveStep::Finished(result) => break DriveOutcome::Finished(result),
                DriveStep::Cancelled => break drive.abort(),
            }
        };
        let exec_ms = duration_to_ms(drive.exec_elapsed(exec_started));
        drop(drive);
        (driven, exec_ms)
    }

    async fn run_after_tool_hooks<F>(
        &self,
        ctx: &mut ToolStepCtx<'_, F>,
        call: &ToolCallContext,
        mut output: ToolOutput,
        exec_ms: u64,
    ) -> SingleToolOutcome
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let mut after_err: Option<CoreError> = None;
        for hook in &self.hooks {
            if let Err(err) = race_cancel(ctx.cancel, hook.after_tool(call, &mut output)).await {
                after_err = Some(err);
                break;
            }
        }
        // 在所有保留输出分支前统一外置/降级工具 Base64 图片，杜绝任何路径泄露原始 Base64。
        let output = self
            .externalize_tool_output(
                &call.session_id,
                &call.tool_name,
                ctx.tool_message_seq,
                output,
            )
            .await;
        match after_err {
            None => {
                emit_event(
                    &self.hooks,
                    ctx.event_sink,
                    AgentEvent::ToolCallFinished {
                        session_id: call.session_id.clone(),
                        step_index: call.step_index,
                        tool_use_id: call.tool_use_id.clone(),
                        tool_name: call.tool_name.clone(),
                        output: output.clone(),
                        duration_ms: exec_ms,
                    },
                )
                .await;
                ctx.step.record_tool(call, output.clone(), exec_ms);
                ctx.tool_result_blocks
                    .push(tool_result_block(call.tool_use_id.clone(), output));
                SingleToolOutcome::Done
            }
            Some(CoreError::Cancelled) => {
                // 工具本身已执行完毕，保留其真实输出后再走取消收尾，绝不丢弃已产生的副作用记录。
                // 该路径不发 ToolCallFinished，实时侧按取消收口；Trace 记 Cancelled 保持历史与实时一致。
                ctx.step
                    .record_cancelled_tool(call, output.clone(), exec_ms);
                ctx.tool_result_blocks
                    .push(tool_result_block(call.tool_use_id.clone(), output));
                SingleToolOutcome::Cancelled
            }
            Some(err) => {
                ctx.step.record_tool(call, output.clone(), exec_ms);
                ctx.tool_result_blocks
                    .push(tool_result_block(call.tool_use_id.clone(), output));
                SingleToolOutcome::Failed(err)
            }
        }
    }

    async fn finalize_cancelled_tool_step<F>(
        &self,
        state: &mut TurnState,
        step: &StepTrace,
        assistant_message: Message,
        tool_uses: &[ToolUseSpec],
        mut tool_result_blocks: Vec<ContentBlock>,
        event_sink: &mut F,
    ) -> Result<RunResult, CoreError>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        for remaining in &tool_uses[tool_result_blocks.len()..] {
            tool_result_blocks.push(ContentBlock::ToolResult {
                tool_use_id: remaining.id.clone(),
                content: vec![ToolResultContent::Text(TOOL_CANCELLED_TEXT.into())],
                is_error: true,
            });
        }
        let tool_message = Message {
            role: Role::Tool,
            content: tool_result_blocks,
        };
        let step_pair = [assistant_message.clone(), tool_message.clone()];
        let batch = make_stored_batch(&state.session_id, &mut state.next_seq, &step_pair);
        // 取消已生效，此处必须直接完成配对原子落盘，绝不能再套 race_cancel；
        // 若存储自身返回 Cancelled，则直接终止且不把未落盘消息混入 turn_messages。
        match self
            .storage
            .append_messages(&state.session_id, &batch)
            .await
        {
            Ok(()) => {
                state.record_assistant_persisted(&batch);
                state.history.extend(batch);
                state.turn_messages.push(assistant_message);
                state.turn_messages.push(tool_message);
                // 配对消息已落盘才写 Cancelled Trace；尽力单次写入，不改变取消终态。
                if let Some(ts) = self.record_aborted_step(&state.scope, step, None).await {
                    state.record_trace_persisted(ts);
                }
            }
            // 存储自身返回取消时消息未落盘，跳过 Trace 以免产生孤儿记录。
            Err(CoreError::Cancelled) => {}
            Err(err) => {
                return state
                    .finish_failed(&*self.storage, &self.hooks, event_sink, err)
                    .await;
            }
        }
        state
            .finish_cancelled(&*self.storage, &self.hooks, event_sink)
            .await
    }

    async fn commit_tool_step<F>(
        &self,
        state: &mut TurnState,
        step: &mut StepTrace,
        assistant_message: Message,
        tool_result_blocks: Vec<ContentBlock>,
        event_sink: &mut F,
    ) -> StepFlow<()>
    where
        F: FnMut(&AgentEvent) + Send,
    {
        let tool_message = Message {
            role: Role::Tool,
            content: tool_result_blocks,
        };
        let step_pair = [assistant_message.clone(), tool_message.clone()];
        let batch = make_stored_batch(&state.session_id, &mut state.next_seq, &step_pair);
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
                return StepFlow::finish(
                    state
                        .finish_cancelled(&*self.storage, &self.hooks, event_sink)
                        .await,
                );
            }
            Err(err) => {
                return StepFlow::finish(
                    state
                        .finish_failed(&*self.storage, &self.hooks, event_sink, err)
                        .await,
                );
            }
        };
        state.history.extend(batch);
        state.turn_messages.push(assistant_message);
        state.turn_messages.push(tool_message);
        state.steps_completed = state.steps_completed.saturating_add(1);
        state.update_last_usage_after_step(step.context_hard_truncated, step.usage, assistant_seq);

        let step_finished = match self.commit_step_trace(&state.scope, step).await {
            Ok((event, trace_ts)) => {
                state.record_trace_persisted(trace_ts);
                event
            }
            Err(CoreError::Cancelled) => {
                return StepFlow::finish(
                    state
                        .finish_cancelled(&*self.storage, &self.hooks, event_sink)
                        .await,
                );
            }
            Err(err) => {
                return StepFlow::finish(
                    state
                        .finish_failed(&*self.storage, &self.hooks, event_sink, err)
                        .await,
                );
            }
        };
        emit_event(&self.hooks, event_sink, step_finished).await;
        StepFlow::Continue(())
    }

    /// 当某步前序工具已成功执行、但后续工具遇到非取消宿主错误时，尽力将配对完整的
    /// `[Assistant(ToolUse×N), Tool(ToolResult×N)]` 原子写入存储，避免丢失已执行记录或留下孤立 `ToolUse`。
    /// 写入成功时返回助手消息的 `created_at_ms` 供 `TurnState` 兜底计时。
    async fn persist_partial_on_error(
        &self,
        session_id: &str,
        next_seq: &mut u64,
        assistant_message: &Message,
        tool_uses: &[ToolUseSpec],
        tool_result_blocks: &mut Vec<ContentBlock>,
        err: &CoreError,
    ) -> Option<i64> {
        if tool_result_blocks.is_empty() {
            return None;
        }
        for remaining in &tool_uses[tool_result_blocks.len()..] {
            tool_result_blocks.push(ContentBlock::ToolResult {
                tool_use_id: remaining.id.clone(),
                content: vec![ToolResultContent::Text(err.to_string())],
                is_error: true,
            });
        }
        let tool_message = Message {
            role: Role::Tool,
            content: std::mem::take(tool_result_blocks),
        };
        let step_pair = [assistant_message.clone(), tool_message];
        let batch = make_stored_batch(session_id, next_seq, &step_pair);
        let assistant_ts = batch.first().map(|item| item.created_at_ms);
        // 原始业务错误优先级更高，此处尽力保存配对历史，不覆盖原始错误返回。
        match self.storage.append_messages(session_id, &batch).await {
            Ok(()) => assistant_ts,
            Err(_) => None,
        }
    }

    async fn externalize_tool_output(
        &self,
        session_id: &str,
        tool_name: &str,
        tool_message_seq: u64,
        output: ToolOutput,
    ) -> ToolOutput {
        super::tool_image_ext::externalize_tool_output(
            &*self.storage,
            session_id,
            tool_name,
            tool_message_seq,
            output,
        )
        .await
    }
}
