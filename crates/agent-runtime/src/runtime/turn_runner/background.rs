//! 后台 ReAct 执行循环、流式事件脱敏转发、轮末快照强刷与终态收尾守卫。

use std::sync::Arc;

use agent_core::{
    AgentEvent, AgentRuntime, CoreError, RunControl, RunOutcome, RunResult, TokenUsage,
    TurnRequest, now_unix_ms,
};

use crate::dto::{
    ChatStreamEvent, IpcError, RunFinishedOutcomeDto, TokenUsageDto, ToolOutputChannelDto,
    redact_sensitive_text, to_ipc_error,
};

use super::super::progress::LiveModelProgressTracker;
use super::super::registry::{RunTerminalGuard, StreamEmitter};
use super::super::snapshot_hook::TurnFileSnapshotHook;
use super::super::{finish_tool_output_redactor, new_tool_output_line_redactor};

pub(in crate::runtime) fn spawn_background_turn(
    agent_runtime: AgentRuntime,
    turn_request: TurnRequest,
    run_control: Arc<RunControl>,
    progress_tracker: LiveModelProgressTracker,
    snapshot_hook: Option<Arc<TurnFileSnapshotHook>>,
    emitter: Arc<StreamEmitter>,
    guard: RunTerminalGuard,
) -> tokio::task::JoinHandle<()> {
    let control_token = run_control.token();
    let is_resume_turn = turn_request.resume_turn;
    tokio::task::spawn(async move {
        let _keep_control_alive = run_control;
        let emitter_for_sink = Arc::clone(&emitter);
        let mut captured_usage: Option<TokenUsage> = None;
        let mut captured_finished_at_ms: Option<i64> = None;
        let mut line_redactor = new_tool_output_line_redactor();

        let turn_result = agent_runtime
            .run_turn_with_control(turn_request, control_token, |event| {
                match event {
                    AgentEvent::UserMessagePersisted { .. } if is_resume_turn => {
                        // 检查点续跑复用既有用户消息，不向前端重复推送 `user_message_committed`；
                        // 内核仍向 `self.hooks` 派发 `UserMessagePersisted` 以锁定工作区文件快照锚点。
                        return;
                    }
                    AgentEvent::RunFinished {
                        usage,
                        finished_at_ms,
                        ..
                    } => {
                        // 过滤跳过内核 RunFinished，仅暂存已累计用量与同源终态时间；
                        // 唯一终态在强制刷盘并释放 RunRegistry 锁后统一发出，同时清空未结束的实时输出缓冲。
                        line_redactor.clear_all();
                        captured_usage = Some(*usage);
                        captured_finished_at_ms = Some(*finished_at_ms);
                        return;
                    }
                    AgentEvent::ToolOutputDelta {
                        step_index,
                        tool_use_id,
                        channel,
                        text,
                        ..
                    } => {
                        for clean_line in line_redactor.push((tool_use_id.clone(), *channel), text)
                        {
                            emitter_for_sink.emit(ChatStreamEvent::ToolOutputDelta {
                                step_index: *step_index,
                                tool_use_id: tool_use_id.clone(),
                                channel: ToolOutputChannelDto::from(*channel),
                                text: clean_line,
                            });
                        }
                        return;
                    }
                    AgentEvent::ToolCallFinished { tool_use_id, .. } => {
                        // 清空该调用行缓冲与抑制态，不补发残行，完整内容以最终输出为准。
                        finish_tool_output_redactor(&mut line_redactor, tool_use_id);
                    }
                    _ => {}
                }
                for projected in progress_tracker.project_event(event) {
                    emitter_for_sink.emit(projected);
                }
            })
            .await;
        line_redactor.clear_all();

        // 在释放 Running 槽位前强刷本轮剩余文件快照，刷盘失败必须显式透出错误（ADR-0023 第 3 节）。
        let flush_result = match snapshot_hook {
            Some(hook) => hook.flush().await,
            None => Ok(()),
        };
        let finished_at_ms = captured_finished_at_ms.unwrap_or_else(now_unix_ms);

        finish_turn_guard(
            turn_result,
            flush_result,
            captured_usage,
            finished_at_ms,
            guard,
        );
    })
}

fn finish_turn_guard(
    turn_result: Result<RunResult, CoreError>,
    flush_result: Result<(), CoreError>,
    captured_usage: Option<TokenUsage>,
    finished_at_ms: i64,
    guard: RunTerminalGuard,
) {
    match (turn_result, flush_result) {
        (Ok(run_result), Ok(())) => {
            let usage = TokenUsageDto::from(run_result.usage);
            match run_result.outcome {
                RunOutcome::Completed => {
                    guard.finish(
                        RunFinishedOutcomeDto::Completed,
                        usage,
                        finished_at_ms,
                        None,
                    );
                }
                RunOutcome::Cancelled => {
                    guard.finish(
                        RunFinishedOutcomeDto::Cancelled,
                        usage,
                        finished_at_ms,
                        None,
                    );
                }
                RunOutcome::MaxStepsExceeded => {
                    guard.finish(
                        RunFinishedOutcomeDto::MaxStepsExceeded,
                        usage,
                        finished_at_ms,
                        None,
                    );
                }
                RunOutcome::Failed { error } => {
                    guard.finish(
                        RunFinishedOutcomeDto::Failed,
                        usage,
                        finished_at_ms,
                        Some(IpcError::internal_error(error)),
                    );
                }
            }
        }
        (Ok(run_result), Err(flush_err)) => {
            let usage = TokenUsageDto::from(run_result.usage);
            guard.finish(
                RunFinishedOutcomeDto::Failed,
                usage,
                finished_at_ms,
                Some(to_ipc_error(&flush_err)),
            );
        }
        (Err(core_err), Ok(())) => {
            let usage = TokenUsageDto::from(captured_usage.unwrap_or_default());
            guard.finish(
                RunFinishedOutcomeDto::Failed,
                usage,
                finished_at_ms,
                Some(to_ipc_error(&core_err)),
            );
        }
        (Err(core_err), Err(flush_err)) => {
            let usage = TokenUsageDto::from(captured_usage.unwrap_or_default());
            let mut ipc_err = to_ipc_error(&core_err);
            ipc_err.message = redact_sensitive_text(&format!(
                "{}（且文件快照落盘失败: {}）",
                ipc_err.message, flush_err
            ));
            guard.finish(
                RunFinishedOutcomeDto::Failed,
                usage,
                finished_at_ms,
                Some(ipc_err),
            );
        }
    }
}
