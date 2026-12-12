#![cfg(windows)]

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use portable_pty::{CommandBuilder, PtySize, native_pty_system};
use tempfile::TempDir;

use crate::integration::build_ephemeral_launch_plan;
use crate::process::{PtyProcessHandle, taskkill_calls_for_pid};
use crate::shell::{HostShellProbe, ResolvedShell, ShellKind, probe_windows_powershell};

fn test_ps_shell() -> ResolvedShell {
    let path = probe_windows_powershell(&HostShellProbe)
        .expect("Windows 环境必须存在 Windows PowerShell 5.1");
    ResolvedShell::new(ShellKind::WindowsPowerShell, path)
}

pub(crate) type SharedPtyWriter = Arc<Mutex<Option<Box<dyn Write + Send>>>>;

pub(crate) struct SpawnedRawPty {
    pub(crate) master: Box<dyn portable_pty::MasterPty + Send>,
    pub(crate) writer: SharedPtyWriter,
    pub(crate) drain: std::thread::JoinHandle<()>,
    pub(crate) child: Box<dyn portable_pty::Child + Send + Sync>,
}

impl SpawnedRawPty {
    fn close(self) {
        let taken = self.writer.lock().expect("writer lock").take();
        drop(taken);
        drop(self.master);
        let _ = self.drain.join();
    }
}

pub(crate) fn spawn_raw_pty_ps(cwd: &Path, command: &str) -> SpawnedRawPty {
    let shell = test_ps_shell();
    let plan = build_ephemeral_launch_plan(shell.kind, command);
    let pair = native_pty_system()
        .openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("打开测试 PTY 失败");
    let mut cmd = CommandBuilder::new(&shell.path);
    cmd.args(&plan.args);
    cmd.cwd(cwd);
    let child = pair.slave.spawn_command(cmd).expect("启动测试子进程失败");
    drop(pair.slave);
    let mut reader = pair.master.try_clone_reader().expect("克隆读句柄失败");
    let writer: SharedPtyWriter = Arc::new(Mutex::new(Some(
        pair.master.take_writer().expect("获取写句柄失败"),
    )));
    let writer_bg = Arc::clone(&writer);
    let drain = std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            if buf[..n].windows(4).any(|w| w == b"\x1b[6n")
                && let Ok(mut guard) = writer_bg.lock()
                && let Some(w) = guard.as_mut()
            {
                let _ = w.write_all(b"\x1b[1;1R");
                let _ = w.flush();
            }
        }
    });
    SpawnedRawPty {
        master: pair.master,
        writer,
        drain,
        child,
    }
}

pub(crate) fn wait_for_pids_sync(path: &Path, min_count: usize, timeout: Duration) -> Vec<u32> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Ok(raw) = fs::read_to_string(path) {
            let pids: Vec<u32> = raw
                .lines()
                .filter_map(|line| line.trim().parse::<u32>().ok())
                .collect();
            if pids.len() >= min_count {
                return pids;
            }
        }
        assert!(
            Instant::now() < deadline,
            "等待写出 PID 文件 `{}` 超时",
            path.display()
        );
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn qprocess_supported() -> bool {
    use std::os::windows::process::CommandExt;
    use std::sync::OnceLock;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    static SUPPORTED: OnceLock<bool> = OnceLock::new();
    *SUPPORTED.get_or_init(|| {
        let self_pid = std::process::id().to_string();
        std::process::Command::new("qprocess")
            .arg(&self_pid)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|out| {
                out.status.success() && String::from_utf8_lossy(&out.stdout).contains(&self_pid)
            })
    })
}

fn is_pid_alive_windows(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    if qprocess_supported() {
        return std::process::Command::new("qprocess")
            .arg(pid.to_string())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .is_ok_and(|out| out.status.success());
    }
    let output = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .expect("调用 tasklist 查询进程存活失败");
    String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
}

fn alive_pids(pids: &[u32]) -> Vec<u32> {
    pids.iter()
        .copied()
        .filter(|&pid| is_pid_alive_windows(pid))
        .collect()
}

pub(crate) fn assert_all_pids_exited_sync(pids: &[u32], timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        let alive = alive_pids(pids);
        if alive.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "进程树回收后仍有孤儿进程存活：{alive:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) fn make_grandchild_cmd(
    dir: &Path,
    stem: &str,
    wait_grandchild: bool,
) -> (std::path::PathBuf, String) {
    let pid_file = dir.join(format!("{stem}.pid"));
    let tmp_file = dir.join(format!("{stem}.pid.tmp"));
    let body = if wait_grandchild {
        format!(
            "$p = Start-Process -FilePath 'ping.exe' -ArgumentList '-n','30','127.0.0.1' -WindowStyle Hidden -PassThru; [System.IO.File]::WriteAllText('{}', ($PID.ToString() + [Environment]::NewLine + $p.Id.ToString())); [System.IO.File]::Move('{}', '{}'); Wait-Process -Id $p.Id",
            tmp_file.display(),
            tmp_file.display(),
            pid_file.display(),
        )
    } else {
        format!(
            "$p = Start-Process -FilePath 'ping.exe' -ArgumentList '-n','30','127.0.0.1' -WindowStyle Hidden -PassThru; [System.IO.File]::WriteAllText('{}', $p.Id.ToString()); [System.IO.File]::Move('{}', '{}')",
            tmp_file.display(),
            tmp_file.display(),
            pid_file.display(),
        )
    };
    (pid_file, body)
}

#[test]
fn windows_job_bound_normal_exit_reaps_descendants_without_taskkill() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let (pid_file, cmd) = make_grandchild_cmd(temp.path(), "normal", false);
    let mut pty = spawn_raw_pty_ps(temp.path(), &cmd);
    let mut handle = PtyProcessHandle::from_child(pty.child.as_ref(), &test_ps_shell().path);
    assert!(
        handle.has_windows_job(),
        "Windows 正常路径必须成功绑定 KILL_ON_JOB_CLOSE Job Object"
    );
    let child_pid = pty.child.process_id().expect("应获取到主进程 PID");
    let bg_pids = wait_for_pids_sync(&pid_file, 1, Duration::from_secs(10));
    let _ = pty.child.wait();
    handle.terminate_after_child_exit();
    pty.close();

    assert!(
        taskkill_calls_for_pid(child_pid).is_empty(),
        "绑定 Job Object 成功时，正常退出清扫不得同步调用 taskkill.exe，实际记录：{:?}",
        taskkill_calls_for_pid(child_pid)
    );
    assert_all_pids_exited_sync(&bg_pids, Duration::from_secs(5));
}

#[test]
fn windows_job_bound_terminate_tree_reaps_descendants_without_taskkill() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let (pid_file, cmd) = make_grandchild_cmd(temp.path(), "term_tree", true);
    let mut pty = spawn_raw_pty_ps(temp.path(), &cmd);
    let mut handle = PtyProcessHandle::from_child(pty.child.as_ref(), &test_ps_shell().path);
    assert!(handle.has_windows_job());
    let child_pid = pty.child.process_id().expect("应获取到主进程 PID");
    let pids = wait_for_pids_sync(&pid_file, 2, Duration::from_secs(10));

    handle.terminate_tree();
    let _ = pty.child.wait();
    pty.close();

    assert!(
        taskkill_calls_for_pid(child_pid).is_empty(),
        "绑定 Job Object 成功时，主动 terminate_tree 不得同步调用 taskkill.exe，实际记录：{:?}",
        taskkill_calls_for_pid(child_pid)
    );
    assert_all_pids_exited_sync(&pids, Duration::from_secs(5));
}

#[test]
fn windows_job_bound_drop_reaps_descendants_without_taskkill() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let (pid_file, cmd) = make_grandchild_cmd(temp.path(), "drop", true);
    let mut pty = spawn_raw_pty_ps(temp.path(), &cmd);
    let handle = PtyProcessHandle::from_child(pty.child.as_ref(), &test_ps_shell().path);
    assert!(handle.has_windows_job());
    let child_pid = pty.child.process_id().expect("应获取到主进程 PID");
    let pids = wait_for_pids_sync(&pid_file, 2, Duration::from_secs(10));

    drop(handle);
    let _ = pty.child.wait();
    pty.close();

    assert!(
        taskkill_calls_for_pid(child_pid).is_empty(),
        "绑定 Job Object 成功时，Drop 不得同步调用 taskkill.exe，实际记录：{:?}",
        taskkill_calls_for_pid(child_pid)
    );
    assert_all_pids_exited_sync(&pids, Duration::from_secs(5));
}

#[test]
fn windows_missing_job_fallback_uses_taskkill_synchronously_on_terminate_tree() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let (pid_file, cmd) = make_grandchild_cmd(temp.path(), "fallback_sync", true);
    let mut pty = spawn_raw_pty_ps(temp.path(), &cmd);
    let mut handle = PtyProcessHandle::from_child_without_job_for_test(pty.child.as_ref());
    assert!(!handle.has_windows_job());
    let child_pid = pty.child.process_id().expect("应获取到主进程 PID");
    let pids = wait_for_pids_sync(&pid_file, 2, Duration::from_secs(10));

    handle.terminate_tree();
    let _ = pty.child.wait();
    pty.close();

    assert!(
        !taskkill_calls_for_pid(child_pid).is_empty(),
        "job.is_none() 兜底路径必须通过 taskkill /T /F 回收进程树"
    );
    assert_all_pids_exited_sync(&pids, Duration::from_secs(5));
}

#[test]
fn windows_missing_job_drop_offloads_taskkill_from_caller_thread() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let (pid_file, cmd) = make_grandchild_cmd(temp.path(), "fallback_drop", true);
    let mut pty = spawn_raw_pty_ps(temp.path(), &cmd);
    let handle = PtyProcessHandle::from_child_without_job_for_test(pty.child.as_ref());
    let child_pid = pty.child.process_id().expect("应获取到主进程 PID");
    let pids = wait_for_pids_sync(&pid_file, 2, Duration::from_secs(10));

    let caller_tid = std::thread::current().id();
    drop(handle);
    let _ = pty.child.wait();
    pty.close();

    let deadline = Instant::now() + Duration::from_secs(5);
    let calls = loop {
        let recorded = taskkill_calls_for_pid(child_pid);
        if !recorded.is_empty() || Instant::now() >= deadline {
            break recorded;
        }
        std::thread::sleep(Duration::from_millis(15));
    };
    assert!(
        !calls.is_empty(),
        "job.is_none() Drop 兜底路径必须在后台触发 taskkill /T /F"
    );
    assert!(
        calls.iter().all(|&tid| tid != caller_tid),
        "job.is_none() Drop 不得在调用线程同步执行 taskkill.exe（caller={caller_tid:?}, calls={calls:?}）"
    );
    assert_all_pids_exited_sync(&pids, Duration::from_secs(5));
}

#[test]
fn windows_appx_path_detection_distinguishes_store_msix_from_standard_shells() {
    use crate::process::is_windows_appx_path;

    assert!(is_windows_appx_path(Path::new(
        r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps\pwsh.exe"
    )));
    assert!(is_windows_appx_path(Path::new(
        r"C:\Program Files\WindowsApps\Microsoft.PowerShell_7.5\pwsh.exe"
    )));
    assert!(!is_windows_appx_path(Path::new(
        r"C:\Program Files\PowerShell\7\pwsh.exe"
    )));
    assert!(!is_windows_appx_path(Path::new(
        r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"
    )));
    assert!(!is_windows_appx_path(Path::new(
        r"C:\Program Files\Git\bin\bash.exe"
    )));
}

#[test]
fn windows_appx_from_child_enables_taskkill_fallback_and_reaps_descendants() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let (pid_file, cmd) = make_grandchild_cmd(temp.path(), "appx_from_child", true);
    let mut pty = spawn_raw_pty_ps(temp.path(), &cmd);
    let appx_shell = Path::new(r"C:\Users\alice\AppData\Local\Microsoft\WindowsApps\pwsh.exe");
    let mut handle = PtyProcessHandle::from_child(pty.child.as_ref(), appx_shell);
    assert!(
        handle.has_windows_job(),
        "普通测试进程应成功绑定 Job，确保仅由 WindowsApps 路径触发兜底接线"
    );
    assert!(
        handle.needs_blocking_fallback(),
        "from_child 对 WindowsApps/MSIX 壳层路径必须启用 taskkill_fallback"
    );
    let child_pid = pty.child.process_id().expect("应获取到主进程 PID");
    let pids = wait_for_pids_sync(&pid_file, 2, Duration::from_secs(10));

    handle.terminate_tree();
    let _ = pty.child.wait();
    pty.close();

    assert!(
        !taskkill_calls_for_pid(child_pid).is_empty(),
        "WindowsApps 路径经由 from_child 接线后，主动 terminate_tree 必须执行 taskkill /T /F"
    );
    assert_all_pids_exited_sync(&pids, Duration::from_secs(5));
}
