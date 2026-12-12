#![cfg(test)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crate::screen::VirtualScreen;

use super::guard::{EphemeralPtyGuard, EphemeralRuntime, SpawnSlot};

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

#[cfg(windows)]
#[tokio::test]
async fn windows_ephemeral_normal_exit_and_future_drop_skip_taskkill() {
    use std::time::{Duration, Instant};

    use agent_core::CancelSource;
    use tempfile::TempDir;

    use crate::filter::SanitizerConfig;
    use crate::process::taskkill_calls_for_pid;
    use crate::shell::{HostShellProbe, ResolvedShell, ShellKind, probe_windows_powershell};
    use crate::types::{EphemeralCommandOptions, EphemeralCommandOutcome};

    let ps = ResolvedShell::new(
        ShellKind::WindowsPowerShell,
        probe_windows_powershell(&HostShellProbe).expect("必须存在 Windows PowerShell 5.1"),
    );
    let temp = TempDir::new().expect("创建临时目录失败");

    // 并发验证两条路径：1) 正常退出；2) 异步 Future 直接 Drop/abort。两者绑定 Job 时均不得调用 taskkill.exe。
    let normal_fut = super::run_ephemeral_command(
        EphemeralCommandOptions {
            shell: ps.clone(),
            command: "Write-Output \"EPHEM_PID=$PID\"".to_owned(),
            cwd: temp.path().to_path_buf(),
            timeout: Duration::from_secs(10),
            cols: Some(80),
            rows: Some(24),
            base_env: None,
            sanitizer: SanitizerConfig::default(),
        },
        CancelSource::new().token(),
        None,
    );

    let pid_file = temp.path().join("ephem_drop.pid");
    let drop_fut = async {
        let handle = tokio::spawn(super::run_ephemeral_command(
            EphemeralCommandOptions {
                shell: ps,
                command: "[System.IO.File]::WriteAllText('ephem_drop.pid.tmp', $PID.ToString()); [System.IO.File]::Move('ephem_drop.pid.tmp', 'ephem_drop.pid'); Start-Sleep -Seconds 30".to_owned(),
                cwd: temp.path().to_path_buf(),
                timeout: Duration::from_secs(20),
                cols: Some(80),
                rows: Some(24),
                base_env: None,
                sanitizer: SanitizerConfig::default(),
            },
            CancelSource::new().token(),
            None,
        ));
        let deadline = Instant::now() + Duration::from_secs(10);
        let drop_pid: u32 = loop {
            if let Ok(raw) = std::fs::read_to_string(&pid_file)
                && let Ok(parsed) = raw.trim().parse::<u32>()
            {
                break parsed;
            }
            assert!(Instant::now() < deadline, "等待写入 ephem_drop.pid 超时");
            tokio::time::sleep(Duration::from_millis(25)).await;
        };
        handle.abort();
        let _ = handle.await;
        drop_pid
    };

    let (normal_res, drop_pid) = tokio::join!(normal_fut, drop_fut);
    let outcome = normal_res.expect("正常命令不应失败");
    let EphemeralCommandOutcome::Completed {
        exit_code: 0,
        plain_output,
        ..
    } = outcome
    else {
        panic!("期望 Completed(0)，实际：{outcome:?}");
    };
    let pid: u32 = plain_output
        .lines()
        .find_map(|line| line.trim().strip_prefix("EPHEM_PID="))
        .and_then(|raw| raw.trim().parse().ok())
        .expect("输出应包含 EPHEM_PID");
    assert!(
        taskkill_calls_for_pid(pid).is_empty(),
        "Windows 正常退出绑定 Job 时不得同步调用 taskkill.exe，实际记录：{:?}",
        taskkill_calls_for_pid(pid)
    );
    assert!(
        taskkill_calls_for_pid(drop_pid).is_empty(),
        "Windows 异步 Future Drop 绑定 Job 时不得调用 taskkill.exe，实际记录：{:?}",
        taskkill_calls_for_pid(drop_pid)
    );
}

#[cfg(windows)]
#[test]
fn windows_ephemeral_guard_drop_defers_fallback_taskkill_to_pty_reaper_before_close() {
    use std::io::{self, Write};
    use std::path::Path;
    use std::sync::mpsc;
    use std::thread::ThreadId;
    use std::time::Duration;

    use tempfile::TempDir;

    use crate::process::{PtyProcessHandle, taskkill_call_records_for_pid};
    use crate::tests::process::{
        assert_all_pids_exited_sync, make_grandchild_cmd, spawn_raw_pty_ps, wait_for_pids_sync,
    };

    struct DropOrderWriter {
        inner: Box<dyn Write + Send>,
        child_pid: u32,
        tx: Option<mpsc::Sender<(ThreadId, Option<String>, bool)>>,
    }

    impl Write for DropOrderWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.inner.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.inner.flush()
        }
    }

    impl Drop for DropOrderWriter {
        fn drop(&mut self) {
            let current = std::thread::current();
            let taskkill_completed = !taskkill_call_records_for_pid(self.child_pid).is_empty();
            if let Some(tx) = self.tx.take() {
                let _ = tx.send((
                    current.id(),
                    current.name().map(ToOwned::to_owned),
                    taskkill_completed,
                ));
            }
        }
    }

    let temp = TempDir::new().expect("创建临时目录失败");
    let (pid_file, cmd) = make_grandchild_cmd(temp.path(), "guard_drop_reaper", true);
    let mut pty = spawn_raw_pty_ps(temp.path(), &cmd);
    let appx_shell = Path::new(r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps\pwsh.exe");
    let handle = PtyProcessHandle::from_child(pty.child.as_ref(), appx_shell);
    assert!(handle.has_windows_job());
    assert!(
        handle.needs_blocking_fallback(),
        "WindowsApps 路径应触发 EphemeralPtyGuard::drop 的 defer_proc 串行回收分支"
    );
    let child_pid = pty.child.process_id().expect("应获取到主进程 PID");
    let pids = wait_for_pids_sync(&pid_file, 2, Duration::from_secs(10));

    let inner_writer = pty
        .writer
        .lock()
        .expect("writer lock")
        .take()
        .expect("raw PTY 应持有写句柄");
    let (drop_tx, drop_rx) = mpsc::channel();
    let observing_writer: Box<dyn Write + Send> = Box::new(DropOrderWriter {
        inner: inner_writer,
        child_pid,
        tx: Some(drop_tx),
    });

    // 刻意留空 threads：同时锁定 `Some(h) if h.needs_blocking_fallback() => true` 与
    // `if threads.is_empty() && !defer_proc` 两条分支，防止退化为在调用线程关柄或与 pty-taskkill 竞态。
    let rt = Arc::new(EphemeralRuntime {
        screen: Mutex::new(VirtualScreen::new(80, 24)),
        writer: Mutex::new(Some(observing_writer)),
        master: Mutex::new(Some(pty.master)),
        process: Mutex::new(Some(handle)),
        closing: AtomicBool::new(false),
        threads: Mutex::new(Vec::new()),
    });
    let slot = Arc::new(SpawnSlot::new());
    let guard = EphemeralPtyGuard::new(Arc::clone(&slot));
    assert!(slot.install_or_abort(rt).is_ok());

    let caller_tid = std::thread::current().id();
    drop(guard);

    let (writer_drop_tid, writer_drop_name, taskkill_done_before_close) = drop_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("pty-reaper 应在 5s 内完成 taskkill 并关闭句柄");
    let _ = pty.child.wait();
    let _ = pty.drain.join();

    let records = taskkill_call_records_for_pid(child_pid);
    assert!(
        !records.is_empty(),
        "兜底 Guard Drop 必须在 pty-reaper 中触发 taskkill /T /F"
    );
    assert!(
        records.iter().all(|rec| rec.thread_id != caller_tid),
        "Guard Drop 不得在调用线程同步执行 taskkill（caller={caller_tid:?}, records={records:?}）"
    );
    assert!(
        records
            .iter()
            .all(|rec| rec.thread_name.as_deref() == Some("pty-reaper")),
        "兜底 taskkill 必须由 pty-reaper 串行执行，不得落回并发 pty-taskkill（records={records:?}）"
    );
    assert_eq!(
        writer_drop_name.as_deref(),
        Some("pty-reaper"),
        "close_handles 必须在 pty-reaper 线程执行，不得提前在调用线程关闭 ConPTY"
    );
    assert_eq!(
        writer_drop_tid, records[0].thread_id,
        "taskkill 与 close_handles 必须运行于同一 pty-reaper 线程"
    );
    assert!(
        taskkill_done_before_close,
        "兜底 taskkill /T /F 必须先于 close_handles / ClosePseudoConsole 完成"
    );
    assert_all_pids_exited_sync(&pids, Duration::from_secs(5));
}

#[tokio::test]
async fn ephemeral_bounded_delta_channel_never_blocks_when_receiver_closes_or_fills() {
    use std::time::Duration;

    use agent_core::CancelSource;
    use tempfile::TempDir;
    use tokio::sync::mpsc;

    use crate::filter::SanitizerConfig;
    use crate::shell::{ShellKind, ShellPreference, resolve_host_shell};
    use crate::types::{EphemeralCommandOptions, EphemeralCommandOutcome};

    #[cfg(windows)]
    let pref = ShellPreference::WindowsPowerShell;
    #[cfg(not(windows))]
    let pref = ShellPreference::Auto;
    let shell = resolve_host_shell(pref)
        .resolved
        .expect("宿主必须至少探测到一个可用 shell");
    let temp = TempDir::new().expect("创建临时目录失败");
    let cmd = match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            "1..20 | ForEach-Object { Write-Output \"DELTA_LINE_$_\" }; Write-Output 'DELTA_END'"
        }
        _ => {
            "i=1; while [ $i -le 20 ]; do printf 'DELTA_LINE_%d\\n' \"$i\"; i=$((i + 1)); done; printf 'DELTA_END\\n'"
        }
    };

    // 刻意构造容量 1 且无人消费的有界通道，验证满队列背压下命令绝不死锁且完整保留虚拟屏输出。
    let (delta_tx, _stalled_rx) = mpsc::channel::<String>(1);
    let outcome = tokio::time::timeout(
        Duration::from_secs(15),
        super::run_ephemeral_command(
            EphemeralCommandOptions {
                shell,
                command: cmd.to_owned(),
                cwd: temp.path().to_path_buf(),
                timeout: Duration::from_secs(10),
                cols: Some(80),
                rows: Some(24),
                base_env: None,
                sanitizer: SanitizerConfig::default(),
            },
            CancelSource::new().token(),
            Some(delta_tx),
        ),
    )
    .await
    .expect("有界流式增量通道背压下不得卡死")
    .expect("命令执行不应失败");

    match outcome {
        EphemeralCommandOutcome::Completed {
            exit_code: 0,
            plain_output,
            ..
        } => {
            assert!(
                plain_output.contains("DELTA_END"),
                "背压丢弃实时预览块后最终虚拟屏输出仍须完整：{plain_output:?}"
            );
        }
        other => panic!("期望 Completed(0)，实际：{other:?}"),
    }
}
