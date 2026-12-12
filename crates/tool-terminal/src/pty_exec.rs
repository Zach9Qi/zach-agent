//! `terminal_exec` 一次性真 PTY 执行路径（ADR-0026 第 3–4 节）：
//! 按需拉起一次性真 PTY、透传含安全 SGR 色彩的流式增量、输出纯文本/彩色展示双轨结果，
//! 并在正常退出、超时、取消或 Future 丢弃时原子回收整棵进程树。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use agent_core::{
    CancelToken, CoreError, ToolOutput, ToolOutputChannel, ToolOutputDelta, ToolProgress,
    ToolResultContent,
};
use terminal_pty::{
    EphemeralCommandOptions, EphemeralCommandOutcome, PtyError, SanitizerConfig,
    run_ephemeral_command,
};
use tokio::sync::mpsc;
use workspace_sandbox::{WorkspacePathValidator, strip_display_path};

use crate::config::{TerminalConfig, resolve_and_validate_cwd};
use crate::output::{
    MAX_STREAM_CAPTURE_BYTES, format_pty_completed_output_with_spill, format_pty_display_text,
    format_pty_timeout_output_with_spill, output_exceeds_budget, truncate_utf8_preserving_sgr,
};
use crate::{ParsedTerminalArgs, TOOL_EXEC, error_output};

const DELTA_FORWARD_DRAIN_GRACE: Duration = Duration::from_millis(100);
/// 一次性 PTY 实时流式增量有界通道容量（64 × 8 KiB = 512 KiB，远超 128 KiB 展示上限且防慢消费 OOM）。
const EPHEMERAL_DELTA_CHANNEL_CAPACITY: usize = 64;
static SPILL_LOG_SEQ: AtomicU64 = AtomicU64::new(0);

/// 转发一次性 PTY 流式增量（保留安全 SGR 色彩），严格遵守 128 KiB 字节上限且不破坏 UTF-8 或 SGR 序列。
pub(crate) fn spawn_delta_forwarder(
    mut rx: mpsc::Receiver<String>,
    progress: ToolProgress,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut emitted = 0usize;
        while let Some(chunk) = rx.recv().await {
            if chunk.is_empty() {
                continue;
            }
            let budget = MAX_STREAM_CAPTURE_BYTES.saturating_sub(emitted);
            if budget == 0 {
                break;
            }
            let text = truncate_utf8_preserving_sgr(&chunk, budget);
            if text.is_empty() {
                break;
            }
            emitted = emitted.saturating_add(text.len());
            let capped = text.len() < chunk.len() || emitted >= MAX_STREAM_CAPTURE_BYTES;
            progress.emit(ToolOutputDelta {
                channel: ToolOutputChannel::Stdout,
                text: text.to_owned(),
            });
            if capped {
                // 锁死 128 KiB 流式上限后立即退出并关闭通道，通知 PTY 泵线程停止后续流式脱敏与缓冲分配。
                break;
            }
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

    let (delta_tx, delta_rx) = mpsc::channel(EPHEMERAL_DELTA_CHANNEL_CAPACITY);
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
            tool_name: TOOL_EXEC.to_owned(),
            message: msg,
        }),
        Ok(EphemeralCommandOutcome::Cancelled { .. }) => Err(CoreError::Cancelled),
        Ok(EphemeralCommandOutcome::TimedOut {
            plain_output,
            display_ansi,
        }) => {
            let header = format!("timeout {}ms", parsed.timeout_ms);
            let spill_path = maybe_spill_plain_log(config, &header, &plain_output);
            Ok(ToolOutput {
                content: vec![ToolResultContent::Text(
                    format_pty_timeout_output_with_spill(
                        parsed.timeout_ms,
                        &plain_output,
                        spill_path.as_deref(),
                    ),
                )],
                is_error: true,
                display_text: format_pty_display_text(&display_ansi),
            })
        }
        Ok(EphemeralCommandOutcome::Completed {
            exit_code,
            plain_output,
            display_ansi,
        }) => {
            let header = format!("exit {exit_code}");
            let spill_path = maybe_spill_plain_log(config, &header, &plain_output);
            Ok(ToolOutput {
                content: vec![ToolResultContent::Text(
                    format_pty_completed_output_with_spill(
                        exit_code,
                        &plain_output,
                        spill_path.as_deref(),
                    ),
                )],
                is_error: exit_code != 0,
                display_text: format_pty_display_text(&display_ansi),
            })
        }
    }
}

fn maybe_spill_plain_log(config: &TerminalConfig, header: &str, plain: &str) -> Option<String> {
    if !output_exceeds_budget(header, plain) {
        return None;
    }
    let dir = config.spill_log_dir.as_deref()?;
    write_spill_log_safely(dir, plain).ok()
}

fn write_spill_log_safely(dir: &Path, plain: &str) -> Result<String, std::io::Error> {
    if let Ok(meta) = fs::symlink_metadata(dir)
        && meta.file_type().is_symlink()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "spill_log_dir cannot be a symlink",
        ));
    }
    fs::create_dir_all(dir)?;
    let canon_dir = fs::canonicalize(dir)?;
    let ts_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let seq = SPILL_LOG_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_path = canon_dir.join(format!("exec_{ts_ms}_{pid}_{seq}.log"));

    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file_path)?;
    file.write_all(plain.as_bytes())?;
    file.flush()?;
    Ok(strip_display_path(&file_path)
        .to_string_lossy()
        .into_owned())
}

#[cfg(test)]
#[path = "tests/pty_exec.rs"]
mod tests;
