//! Agent 一次性按需真 PTY 命令执行器（ADR-0026 第 2、3 节）：
//! - 不进全局 `PtyManager` 注册表、不显示于人类终端面板、不写磁盘临时脚本；
//! - 复用统一 `portable-pty`、`build_pty_env`、`OutputSanitizer`（含 Rust `CSI 6 n` 代答）、`VirtualScreen` 与 `PtyProcessHandle`；
//! - 通过 RAII `EphemeralPtyGuard` 保障正常退出（清扫逃逸孙进程）、超时、取消与 Future 直接 `Drop`/`abort` 全路径零进程/ConPTY 残留。

mod guard;
mod io;
mod spawn;
#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use agent_core::{CancelToken, ignore_cleanup_err, lock_unpoisoned};
use tokio::sync::mpsc;

use crate::types::{EphemeralCommandOptions, EphemeralCommandOutcome, PtyError};

use guard::{EphemeralPtyGuard, SpawnSlot};
use spawn::{SpawnedEphemeral, spawn_ephemeral_runtime, validate_ephemeral_options};

const POST_KILL_DRAIN_GRACE: Duration = Duration::from_millis(250);

/// 按需拉起一次性真 PTY 执行单条受控命令，结束后原子销毁整棵进程树与 ConPTY 句柄。
pub async fn run_ephemeral_command(
    opts: EphemeralCommandOptions,
    cancel: CancelToken,
    delta_tx: Option<mpsc::UnboundedSender<String>>,
) -> Result<EphemeralCommandOutcome, PtyError> {
    validate_ephemeral_options(&opts)?;
    if cancel.is_cancelled() {
        return Ok(EphemeralCommandOutcome::Cancelled {
            plain_output: String::new(),
            display_ansi: String::new(),
        });
    }

    let timeout = opts.timeout;
    let slot = Arc::new(SpawnSlot::new());
    let mut guard = EphemeralPtyGuard::new(Arc::clone(&slot));
    let spawn_slot = Arc::clone(&slot);

    let Some(SpawnedEphemeral { rt, mut done_rx }) =
        tokio::task::spawn_blocking(move || spawn_ephemeral_runtime(opts, delta_tx, spawn_slot))
            .await
            .map_err(|err| PtyError::Io(format!("启动一次性 PTY 后台任务异常中止: {err}")))??
    else {
        return Ok(EphemeralCommandOutcome::Cancelled {
            plain_output: String::new(),
            display_ansi: String::new(),
        });
    };

    if cancel.is_cancelled() {
        guard.finalize_blocking(true).await;
        let (plain_output, display_ansi) = rt.snapshot_dual();
        return Ok(EphemeralCommandOutcome::Cancelled {
            plain_output,
            display_ansi,
        });
    }

    enum WaitState {
        Completed(i32),
        TimedOut,
        Cancelled,
    }

    let wait_state = tokio::select! {
        biased;
        () = cancel.cancelled() => WaitState::Cancelled,
        () = tokio::time::sleep(timeout) => WaitState::TimedOut,
        res = &mut done_rx => WaitState::Completed(res.unwrap_or(-1)),
    };

    match wait_state {
        WaitState::Completed(exit_code) => {
            guard.finalize_blocking(false).await;
            let (plain_output, display_ansi) = rt.snapshot_dual();
            Ok(EphemeralCommandOutcome::Completed {
                exit_code,
                plain_output,
                display_ansi,
            })
        }
        WaitState::TimedOut => {
            // 先强杀进程树并关柄，允许读泵在短宽限内将已写入缓冲的尾部输出推进虚拟屏后再回收。
            let rt_kill = Arc::clone(&rt);
            ignore_cleanup_err(
                tokio::task::spawn_blocking(move || {
                    if let Some(mut proc_handle) = lock_unpoisoned(&rt_kill.process).take() {
                        proc_handle.terminate_tree();
                    }
                    rt_kill.close_handles();
                })
                .await,
            );
            ignore_cleanup_err(tokio::time::timeout(POST_KILL_DRAIN_GRACE, &mut done_rx).await);
            guard.finalize_blocking(true).await;
            let (plain_output, display_ansi) = rt.snapshot_dual();
            Ok(EphemeralCommandOutcome::TimedOut {
                plain_output,
                display_ansi,
            })
        }
        WaitState::Cancelled => {
            guard.finalize_blocking(true).await;
            let (plain_output, display_ansi) = rt.snapshot_dual();
            Ok(EphemeralCommandOutcome::Cancelled {
                plain_output,
                display_ansi,
            })
        }
    }
}
