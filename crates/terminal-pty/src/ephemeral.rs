//! Agent 一次性按需真 PTY 命令执行器（ADR-0026 第 2、3 节）：
//! - 不进全局 `PtyManager` 注册表、不显示于人类终端面板、不写磁盘临时脚本；
//! - 复用统一 `portable-pty`、`build_pty_env`、`OutputSanitizer`（含 Rust `CSI 6 n` 代答）、`VirtualScreen` 与 `PtyProcessHandle`；
//! - 通过 RAII `EphemeralPtyGuard` 保障正常退出（清扫逃逸孙进程）、超时、取消与 Future 直接 `Drop`/`abort` 全路径零进程/ConPTY 残留。

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc as std_mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use agent_core::{CancelToken, ignore_cleanup_err, lock_unpoisoned};
use portable_pty::{CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{mpsc, oneshot};

use crate::env::{PtyEnvProfile, build_pty_env};
use crate::filter::{
    MAX_DSR_REPLIES_PER_CHUNK, OutputSanitizer, SanitizedAction, format_dsr_cursor_reply,
};
use crate::integration::build_ephemeral_launch_plan;
use crate::process::{PtyProcessHandle, cleanup_failed_spawn};
use crate::screen::{DEFAULT_SCROLLBACK_ROWS, VirtualScreen};
use crate::types::{
    BATCH_FLUSH_BYTES, BATCH_FLUSH_INTERVAL, DEFAULT_PTY_COLS, DEFAULT_PTY_ROWS,
    EphemeralCommandOptions, EphemeralCommandOutcome, MAX_EPHEMERAL_COMMAND_UTF16_UNITS, PtyError,
};

const MIN_PTY_COLS: u16 = 20;
const MAX_PTY_COLS: u16 = 500;
const MIN_PTY_ROWS: u16 = 5;
const MAX_PTY_ROWS: u16 = 200;
const POST_KILL_DRAIN_GRACE: Duration = Duration::from_millis(250);

struct EphemeralRuntime {
    screen: Mutex<VirtualScreen>,
    writer: Mutex<Option<Box<dyn Write + Send>>>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    process: Mutex<Option<PtyProcessHandle>>,
    closing: AtomicBool,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl EphemeralRuntime {
    fn close_handles(&self) {
        let writer = lock_unpoisoned(&self.writer).take();
        drop(writer);
        let master = lock_unpoisoned(&self.master).take();
        drop(master);
    }

    fn terminate_and_close_blocking(&self, immediate: bool) {
        self.closing.store(true, Ordering::SeqCst);
        if let Some(mut proc_handle) = lock_unpoisoned(&self.process).take() {
            if immediate {
                proc_handle.terminate_tree_immediate();
            } else {
                proc_handle.terminate_tree();
            }
        }
        self.close_handles();
    }

    fn take_threads(&self) -> Vec<JoinHandle<()>> {
        std::mem::take(&mut *lock_unpoisoned(&self.threads))
    }

    fn snapshot_dual(&self) -> (String, String) {
        let mut screen = lock_unpoisoned(&self.screen);
        let captured = screen.read_sanitized_dual_full_plain(Some(DEFAULT_SCROLLBACK_ROWS));
        (captured.plain, captured.display_ansi)
    }

    fn write_dsr_replies(&self, replies: &[Vec<u8>]) {
        if replies.is_empty() {
            return;
        }
        let mut guard = lock_unpoisoned(&self.writer);
        if let Some(writer) = guard.as_mut() {
            for reply in replies {
                ignore_cleanup_err(writer.write_all(reply));
            }
            ignore_cleanup_err(writer.flush());
        }
    }
}

/// 前置跨线程启动槽位：在 `spawn_blocking` 启动之前即由 [`EphemeralPtyGuard`] 持有。
/// 无论 Future 在 `spawn_blocking` 启动前、`spawn_command` 期间还是注册完成后被 Drop/abort，
/// 均通过单一互斥锁建立全序关系，保证运行时必由调用方或启动线程原子终止并回收全部线程，杜绝启动窗口泄漏。
struct SpawnSlot {
    state: Mutex<SpawnSlotState>,
}

struct SpawnSlotState {
    aborted: bool,
    runtime: Option<Arc<EphemeralRuntime>>,
}

impl SpawnSlot {
    fn new() -> Self {
        Self {
            state: Mutex::new(SpawnSlotState {
                aborted: false,
                runtime: None,
            }),
        }
    }

    fn is_aborted(&self) -> bool {
        lock_unpoisoned(&self.state).aborted
    }

    /// 启动线程完成构造后登记运行时；若外层守卫已提前 Drop，立即返回 `Err(rt)` 交由启动线程原地强杀并回收。
    fn install_or_abort(&self, rt: Arc<EphemeralRuntime>) -> Result<(), Arc<EphemeralRuntime>> {
        let mut guard = lock_unpoisoned(&self.state);
        if guard.aborted {
            return Err(rt);
        }
        guard.runtime = Some(rt);
        Ok(())
    }

    /// 标记中止并原子取出已登记的运行时（幂等，至多返回一次 `Some`）。
    fn abort_and_take(&self) -> Option<Arc<EphemeralRuntime>> {
        let mut guard = lock_unpoisoned(&self.state);
        guard.aborted = true;
        guard.runtime.take()
    }
}

/// RAII 一次性 PTY 清理守卫：在调用 `spawn_blocking` 之前即创建并持有 [`SpawnSlot`]，
/// 确保 Future 无论正常返回、超时、取消还是在任意启动/执行阶段被外层 `abort()` 直接 `Drop`，
/// 均必终止整棵进程树、释放 ConPTY 句柄并回收后台 IO 线程。
struct EphemeralPtyGuard {
    slot: Arc<SpawnSlot>,
}

impl EphemeralPtyGuard {
    fn new(slot: Arc<SpawnSlot>) -> Self {
        Self { slot }
    }

    /// 正常退出或超时/取消后的异步收尾：在阻塞线程池里彻底清扫残留孙进程、关柄并 `join` 全部线程。
    async fn finalize_blocking(&mut self, immediate: bool) {
        let Some(rt) = self.slot.abort_and_take() else {
            return;
        };
        ignore_cleanup_err(
            tokio::task::spawn_blocking(move || {
                rt.terminate_and_close_blocking(immediate);
                for handle in rt.take_threads() {
                    ignore_cleanup_err(handle.join());
                }
            })
            .await,
        );
    }
}

impl Drop for EphemeralPtyGuard {
    fn drop(&mut self) {
        let Some(rt) = self.slot.abort_and_take() else {
            return;
        };
        rt.terminate_and_close_blocking(true);
        let threads = rt.take_threads();
        if !threads.is_empty() {
            // 将线程 join 交给独立回收线程，防止 Drop 在异步工作线程上阻塞，同时保证线程资源被完整回收。
            ignore_cleanup_err(
                thread::Builder::new()
                    .name("pty-reaper".into())
                    .spawn(move || {
                        for handle in threads {
                            ignore_cleanup_err(handle.join());
                        }
                    }),
            );
        }
    }
}

fn validate_ephemeral_options(opts: &EphemeralCommandOptions) -> Result<(), PtyError> {
    if opts.command.trim().is_empty() || opts.command.contains('\0') {
        return Err(PtyError::InvalidInput(
            "命令为空或包含非法空字符".to_owned(),
        ));
    }
    let utf16_units = opts.command.encode_utf16().count();
    if utf16_units > MAX_EPHEMERAL_COMMAND_UTF16_UNITS {
        return Err(PtyError::InvalidInput(format!(
            "命令过长：{utf16_units} 个 UTF-16 码元，超过上限 {MAX_EPHEMERAL_COMMAND_UTF16_UNITS}，请拆分命令或改写为脚本文件后执行"
        )));
    }
    let cwd_lossy = opts.cwd.to_string_lossy();
    if cwd_lossy.is_empty() || cwd_lossy.contains('\0') {
        return Err(PtyError::InvalidInput(
            "工作目录 cwd 非法或包含空字符".to_owned(),
        ));
    }
    if !opts.cwd.is_dir() {
        return Err(PtyError::InvalidInput(format!(
            "工作目录不存在或不是目录：`{}`",
            opts.cwd.display()
        )));
    }
    Ok(())
}

struct SpawnedEphemeral {
    rt: Arc<EphemeralRuntime>,
    done_rx: oneshot::Receiver<i32>,
}

fn spawn_ephemeral_runtime(
    opts: EphemeralCommandOptions,
    delta_tx: Option<mpsc::UnboundedSender<String>>,
    slot: Arc<SpawnSlot>,
) -> Result<Option<SpawnedEphemeral>, PtyError> {
    if slot.is_aborted() {
        return Ok(None);
    }

    let cols = opts
        .cols
        .unwrap_or(DEFAULT_PTY_COLS)
        .clamp(MIN_PTY_COLS, MAX_PTY_COLS);
    let rows = opts
        .rows
        .unwrap_or(DEFAULT_PTY_ROWS)
        .clamp(MIN_PTY_ROWS, MAX_PTY_ROWS);

    let plan = build_ephemeral_launch_plan(opts.shell.kind, &opts.command);
    let raw_env: Vec<_> = opts
        .base_env
        .unwrap_or_else(|| std::env::vars_os().collect());
    let mut clean_env = build_pty_env(PtyEnvProfile::EphemeralCommand, &opts.shell, raw_env);
    clean_env.retain(|(k, _)| {
        !plan.extra_env.iter().any(|(ek, _)| {
            k.to_string_lossy()
                .eq_ignore_ascii_case(&ek.to_string_lossy())
        })
    });
    clean_env.extend(plan.extra_env);

    let pair = native_pty_system()
        .openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|err| PtyError::Io(format!("打开 PTY 失败: {err}")))?;

    if slot.is_aborted() {
        return Ok(None);
    }

    let mut cmd = CommandBuilder::new(&opts.shell.path);
    cmd.args(&plan.args);
    cmd.cwd(&opts.cwd);
    cmd.env_clear();
    for (k, v) in clean_env {
        cmd.env(k, v);
    }

    let child = pair
        .slave
        .spawn_command(cmd)
        .map_err(|err| PtyError::Io(format!("启动终端子进程失败: {err}")))?;
    drop(pair.slave);

    let proc_handle = PtyProcessHandle::from_child(child.as_ref());
    if slot.is_aborted() {
        cleanup_failed_spawn(proc_handle, child, pair.master);
        return Ok(None);
    }

    let reader = match pair.master.try_clone_reader() {
        Ok(reader) => reader,
        Err(err) => {
            cleanup_failed_spawn(proc_handle, child, pair.master);
            return Err(PtyError::Io(format!("克隆 PTY 读句柄失败: {err}")));
        }
    };
    let writer = match pair.master.take_writer() {
        Ok(writer) => writer,
        Err(err) => {
            drop(reader);
            cleanup_failed_spawn(proc_handle, child, pair.master);
            return Err(PtyError::Io(format!("获取 PTY 写句柄失败: {err}")));
        }
    };

    let rt = Arc::new(EphemeralRuntime {
        screen: Mutex::new(VirtualScreen::new(cols, rows)),
        writer: Mutex::new(Some(writer)),
        master: Mutex::new(Some(pair.master)),
        process: Mutex::new(Some(proc_handle)),
        closing: AtomicBool::new(false),
        threads: Mutex::new(Vec::new()),
    });

    let (done_tx, done_rx) = oneshot::channel();
    start_ephemeral_io_threads(&rt, reader, child, opts.sanitizer, delta_tx, done_tx);
    if let Err(orphaned_rt) = slot.install_or_abort(Arc::clone(&rt)) {
        orphaned_rt.terminate_and_close_blocking(true);
        for handle in orphaned_rt.take_threads() {
            ignore_cleanup_err(handle.join());
        }
        return Ok(None);
    }
    Ok(Some(SpawnedEphemeral { rt, done_rx }))
}

fn start_ephemeral_io_threads(
    rt: &Arc<EphemeralRuntime>,
    mut reader: Box<dyn Read + Send>,
    mut child: Box<dyn portable_pty::Child + Send + Sync>,
    sanitizer_config: crate::filter::SanitizerConfig,
    delta_tx: Option<mpsc::UnboundedSender<String>>,
    done_tx: oneshot::Sender<i32>,
) {
    let (raw_tx, raw_rx) = std_mpsc::sync_channel::<Vec<u8>>(64);
    let rt_reader = Arc::clone(rt);
    let reader_handle = thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if rt_reader.closing.load(Ordering::Relaxed) {
                        continue;
                    }
                    if raw_tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let (exit_tx, exit_rx) = std_mpsc::sync_channel::<i32>(1);
    let rt_waiter = Arc::clone(rt);
    let waiter_handle = thread::spawn(move || {
        let exit_code = child
            .wait()
            .ok()
            .and_then(|st| i32::try_from(st.exit_code()).ok())
            .unwrap_or(-1);
        ignore_cleanup_err(exit_tx.send(exit_code));
        // 子进程主进程退出后先清扫可能逃逸的后台孙进程，再关闭 writer/master 触发 ConPTY 排空与 reader EOF，
        // 防止 `sleep 30 &` 等后台子进程继续持有 ConPTY 管道导致命令卡住不返回。
        if let Some(mut proc_handle) = lock_unpoisoned(&rt_waiter.process).take() {
            proc_handle.terminate_tree();
        }
        rt_waiter.close_handles();
    });

    let rt_pump = Arc::clone(rt);
    let pump_handle = thread::spawn(move || {
        let mut sanitizer = OutputSanitizer::new(sanitizer_config);
        let mut batch = Vec::with_capacity(BATCH_FLUSH_BYTES);
        let mut utf8_tail: Vec<u8> = Vec::with_capacity(4);

        while let Ok(first) = raw_rx.recv() {
            if rt_pump.closing.load(Ordering::Relaxed) {
                continue;
            }
            batch.extend_from_slice(&first);
            let deadline = Instant::now() + BATCH_FLUSH_INTERVAL;
            while batch.len() < BATCH_FLUSH_BYTES && !rt_pump.closing.load(Ordering::Relaxed) {
                let Some(rem) = deadline.checked_duration_since(Instant::now()) else {
                    break;
                };
                match raw_rx.recv_timeout(rem) {
                    Ok(chunk) => batch.extend_from_slice(&chunk),
                    Err(
                        std_mpsc::RecvTimeoutError::Timeout
                        | std_mpsc::RecvTimeoutError::Disconnected,
                    ) => break,
                }
            }
            if !batch.is_empty() && !rt_pump.closing.load(Ordering::Relaxed) {
                process_ephemeral_batch(
                    &rt_pump,
                    &mut sanitizer,
                    &batch,
                    &mut utf8_tail,
                    delta_tx.as_ref(),
                );
            }
            batch.clear();
        }
        if !utf8_tail.is_empty()
            && !rt_pump.closing.load(Ordering::Relaxed)
            && let Some(tx) = delta_tx.as_ref()
        {
            let tail_text = String::from_utf8_lossy(&utf8_tail);
            let safe = security_redact::sanitize_sgr_only(&tail_text);
            if !safe.is_empty() {
                ignore_cleanup_err(tx.send(safe));
            }
        }

        let exit_code = exit_rx.recv().unwrap_or(-1);
        drop(delta_tx);
        ignore_cleanup_err(done_tx.send(exit_code));
    });

    let mut threads = lock_unpoisoned(&rt.threads);
    threads.push(waiter_handle);
    threads.push(reader_handle);
    threads.push(pump_handle);
}

fn trim_incomplete_utf8_tail(bytes: &[u8]) -> (&[u8], &[u8]) {
    let len = bytes.len();
    let check_start = len.saturating_sub(3);
    for start in check_start..len {
        let b = bytes[start];
        if (b & 0b1100_0000) == 0b1000_0000 {
            continue;
        }
        let expected_len = if b < 0x80 {
            1
        } else if (b & 0b1110_0000) == 0b1100_0000 {
            2
        } else if (b & 0b1111_0000) == 0b1110_0000 {
            3
        } else if (b & 0b1111_1000) == 0b1111_0000 {
            4
        } else {
            continue;
        };
        let actual_len = len - start;
        if actual_len < expected_len
            && bytes[start + 1..]
                .iter()
                .all(|&c| (c & 0b1100_0000) == 0b1000_0000)
        {
            return (&bytes[..start], &bytes[start..]);
        }
    }
    (bytes, &[])
}

fn process_ephemeral_batch(
    rt: &EphemeralRuntime,
    sanitizer: &mut OutputSanitizer,
    raw: &[u8],
    utf8_tail: &mut Vec<u8>,
    delta_tx: Option<&mpsc::UnboundedSender<String>>,
) {
    let actions = sanitizer.feed(raw);
    if actions.is_empty() {
        return;
    }
    let mut dsr_replies: Vec<Vec<u8>> = Vec::new();
    let mut display_bytes = Vec::new();

    {
        let mut screen = lock_unpoisoned(&rt.screen);
        for action in actions {
            match action {
                SanitizedAction::Display(bytes) => {
                    screen.process(&bytes);
                    display_bytes.extend_from_slice(&bytes);
                }
                SanitizedAction::DsrCursorQuery => {
                    if dsr_replies.len() < MAX_DSR_REPLIES_PER_CHUNK {
                        let (r, c) = screen.cursor_position_1based();
                        dsr_replies.push(format_dsr_cursor_reply(r, c));
                    }
                }
                SanitizedAction::Osc633(_) => {}
            }
        }
    }

    rt.write_dsr_replies(&dsr_replies);
    if !display_bytes.is_empty()
        && let Some(tx) = delta_tx
    {
        let combined;
        let slice = if utf8_tail.is_empty() {
            display_bytes.as_slice()
        } else {
            let mut merged = std::mem::take(utf8_tail);
            merged.extend_from_slice(&display_bytes);
            combined = merged;
            combined.as_slice()
        };
        let (head, tail) = trim_incomplete_utf8_tail(slice);
        if !tail.is_empty() {
            utf8_tail.extend_from_slice(tail);
        }
        if !head.is_empty() {
            let raw_text = String::from_utf8_lossy(head);
            let safe_sgr = security_redact::sanitize_sgr_only(&raw_text);
            if !safe_sgr.is_empty() {
                ignore_cleanup_err(tx.send(safe_sgr));
            }
        }
    }
}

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

#[cfg(test)]
mod tests {
    use super::*;

    fn dummy_runtime() -> Arc<EphemeralRuntime> {
        Arc::new(EphemeralRuntime {
            screen: Mutex::new(VirtualScreen::new(80, 24)),
            writer: Mutex::new(None),
            master: Mutex::new(None),
            process: Mutex::new(None),
            closing: AtomicBool::new(false),
            threads: Mutex::new(Vec::new()),
        })
    }

    #[test]
    fn spawn_slot_rejects_install_when_guard_dropped_during_spawn_window() {
        let slot = Arc::new(SpawnSlot::new());
        let guard = EphemeralPtyGuard::new(Arc::clone(&slot));
        assert!(!slot.is_aborted());

        // 模拟 Future 在 spawn_blocking 返回前直接被 Drop/abort
        drop(guard);
        assert!(slot.is_aborted());

        let rt = dummy_runtime();
        let rejected = slot
            .install_or_abort(Arc::clone(&rt))
            .expect_err("已中止的启动槽位必须拒绝登记并返回运行时供原地回收");
        assert!(Arc::ptr_eq(&rejected, &rt));
    }

    #[test]
    fn spawn_slot_hands_installed_runtime_to_guard_drop_atomically() {
        let slot = Arc::new(SpawnSlot::new());
        let guard = EphemeralPtyGuard::new(Arc::clone(&slot));
        let rt = dummy_runtime();

        assert!(
            slot.install_or_abort(Arc::clone(&rt)).is_ok(),
            "未中止的槽位应成功登记运行时"
        );
        assert!(!rt.closing.load(Ordering::SeqCst));

        // 模拟 spawn_blocking 已安装运行时但 .await 尚未恢复时 Future 被 Drop
        drop(guard);
        assert!(
            rt.closing.load(Ordering::SeqCst),
            "Guard Drop 必须立即终止并关闭已登记的运行时"
        );
        assert!(
            slot.abort_and_take().is_none(),
            "运行时仅允许被原子取出一次"
        );
    }
}
