//! `terminal_exec` 一次性真 PTY 执行路径（ADR-0026 第 3–4 节）：
//! 按需拉起一次性真 PTY、透传含安全 SGR 色彩的流式增量、输出纯文本/彩色展示双轨结果，
//! 并在正常退出、超时、取消或 Future 丢弃时原子回收整棵进程树。

use std::time::Duration;

use agent_core::{
    CancelToken, CoreError, ToolOutput, ToolOutputChannel, ToolOutputDelta, ToolProgress,
    ToolResultContent,
};
use terminal_pty::{
    EphemeralCommandOptions, EphemeralCommandOutcome, PtyError, SanitizerConfig,
    run_ephemeral_command,
};
use tokio::sync::mpsc;
use workspace_sandbox::WorkspacePathValidator;

use crate::config::{TerminalConfig, resolve_and_validate_cwd};
use crate::output::{
    MAX_STREAM_CAPTURE_BYTES, format_pty_completed_output, format_pty_display_text,
    format_pty_timeout_output, truncate_utf8_preserving_sgr,
};
use crate::{ParsedTerminalArgs, TERMINAL_TOOL_NAME, error_output};

const DELTA_FORWARD_DRAIN_GRACE: Duration = Duration::from_millis(100);

/// 转发一次性 PTY 流式增量（保留安全 SGR 色彩），严格遵守 128 KiB 字节上限且不破坏 UTF-8 或 SGR 序列。
pub(crate) fn spawn_delta_forwarder(
    mut rx: mpsc::UnboundedReceiver<String>,
    progress: ToolProgress,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut emitted = 0usize;
        while let Some(chunk) = rx.recv().await {
            if emitted >= MAX_STREAM_CAPTURE_BYTES || chunk.is_empty() {
                continue;
            }
            let budget = MAX_STREAM_CAPTURE_BYTES - emitted;
            let text = truncate_utf8_preserving_sgr(&chunk, budget);
            if text.is_empty() {
                emitted = MAX_STREAM_CAPTURE_BYTES;
                continue;
            }
            emitted = emitted.saturating_add(text.len());
            if text.len() < chunk.len() {
                // 锁死流式上限，避免后续较短块插队破坏输出顺序。
                emitted = MAX_STREAM_CAPTURE_BYTES;
            }
            progress.emit(ToolOutputDelta {
                channel: ToolOutputChannel::Stdout,
                text: text.to_owned(),
            });
        }
    })
}

/// RAII 后台任务中止守卫：若上层 `ToolDrive::abort()` 直接 Drop Future 或排空超时，立即中止转发任务。
struct AbortOnDrop(Option<tokio::task::JoinHandle<()>>);

impl AbortOnDrop {
    fn new(handle: tokio::task::JoinHandle<()>) -> Self {
        Self(Some(handle))
    }

    async fn drain_or_abort(mut self, grace: Duration) {
        if let Some(mut handle) = self.0.take()
            && tokio::time::timeout(grace, &mut handle).await.is_err()
        {
            handle.abort();
        }
    }
}

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        if let Some(handle) = self.0.take() {
            handle.abort();
        }
    }
}

pub(crate) async fn execute_via_ephemeral_pty(
    validator: &WorkspacePathValidator,
    config: &TerminalConfig,
    parsed: &ParsedTerminalArgs,
    cancel: CancelToken,
    progress: ToolProgress,
) -> Result<ToolOutput, CoreError> {
    let cwd = match resolve_and_validate_cwd(validator, config, parsed.cwd.as_deref()) {
        Ok(dir) => dir,
        Err(message) => return Ok(error_output(message)),
    };

    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }

    let (delta_tx, delta_rx) = mpsc::unbounded_channel();
    let forwarder = AbortOnDrop::new(spawn_delta_forwarder(delta_rx, progress));

    let opts = EphemeralCommandOptions {
        shell: config.shell.clone(),
        command: parsed.command.clone(),
        cwd,
        timeout: Duration::from_millis(parsed.timeout_ms),
        cols: None,
        rows: None,
        base_env: config.base_env.clone(),
        sanitizer: SanitizerConfig::default(),
    };

    let outcome = run_ephemeral_command(opts, cancel, Some(delta_tx)).await;
    forwarder.drain_or_abort(DELTA_FORWARD_DRAIN_GRACE).await;

    match outcome {
        Err(PtyError::InvalidInput(msg) | PtyError::NotFound(msg) | PtyError::Exited(msg)) => {
            Ok(error_output(msg))
        }
        Err(PtyError::Io(msg)) => Err(CoreError::Tool {
            tool_name: TERMINAL_TOOL_NAME.to_owned(),
            message: msg,
        }),
        Ok(EphemeralCommandOutcome::Cancelled { .. }) => Err(CoreError::Cancelled),
        Ok(EphemeralCommandOutcome::TimedOut {
            plain_output,
            display_ansi,
        }) => Ok(ToolOutput {
            content: vec![ToolResultContent::Text(format_pty_timeout_output(
                parsed.timeout_ms,
                &plain_output,
            ))],
            is_error: true,
            display_text: format_pty_display_text(&display_ansi),
        }),
        Ok(EphemeralCommandOutcome::Completed {
            exit_code,
            plain_output,
            display_ansi,
        }) => Ok(ToolOutput {
            content: vec![ToolResultContent::Text(format_pty_completed_output(
                exit_code,
                &plain_output,
            ))],
            is_error: exit_code != 0,
            display_text: format_pty_display_text(&display_ansi),
        }),
    }
}

#[cfg(test)]
#[path = "tests/pty_exec.rs"]
mod tests;
