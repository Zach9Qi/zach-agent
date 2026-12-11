//! 跨平台 PTY 子进程树托管与零孤儿回收（Windows ConPTY + Job Object + taskkill；Unix 进程组 SIGTERM -> 200ms -> SIGKILL）。

#[cfg(unix)]
use std::time::{Duration, Instant};

use agent_core::ignore_cleanup_err;
use portable_pty::{Child, ChildKiller};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 跨平台进程树守卫：Windows 持有带 `KILL_ON_JOB_CLOSE` 的 Job Object，Unix 持有进程组 leader PID。
#[derive(Debug)]
pub(crate) struct PtyProcessHandle {
    pid: Option<u32>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    terminated: bool,
    #[cfg(windows)]
    job: Option<win32job::Job>,
}

impl PtyProcessHandle {
    /// 接管刚通过 `portable-pty` 启动的子进程，并在 Windows 上立即绑定 `KILL_ON_JOB_CLOSE` Job Object。
    pub(crate) fn from_child(child: &(dyn Child + Send + Sync)) -> Self {
        let pid = child.process_id();
        let killer = child.clone_killer();
        #[cfg(windows)]
        let job = attach_windows_job(child.as_raw_handle());
        Self {
            pid,
            killer,
            terminated: false,
            #[cfg(windows)]
            job,
        }
    }

    /// 终止整棵进程树（Windows：`taskkill /T /F` -> drop Job -> `killer.kill()`；Unix：`SIGTERM -> 200ms -> SIGKILL` -> `killer.kill()`）。
    pub(crate) fn terminate_tree(&mut self) {
        self.terminated = true;
        #[cfg(windows)]
        {
            if let Some(pid) = self.pid {
                run_taskkill_sync(pid);
            }
            drop(self.job.take());
            ignore_cleanup_err(self.killer.kill());
        }

        #[cfg(unix)]
        {
            if let Some(pid) = self.pid {
                terminate_unix_process_group(pid);
            }
            ignore_cleanup_err(self.killer.kill());
        }

        #[cfg(not(any(windows, unix)))]
        {
            ignore_cleanup_err(self.killer.kill());
        }
    }

    /// 同步快速强杀路径（供 RAII `Drop` 调用，不等待优雅退出窗口，避免阻塞异步运行时工作线程）。
    pub(crate) fn terminate_tree_immediate(&mut self) {
        self.terminated = true;
        #[cfg(windows)]
        {
            // 先关闭带 KILL_ON_JOB_CLOSE 的 Job Object 原子终止已绑定子树，再用 taskkill 兜底脱链进程。
            drop(self.job.take());
            if let Some(pid) = self.pid {
                run_taskkill_sync(pid);
            }
            ignore_cleanup_err(self.killer.kill());
        }

        #[cfg(unix)]
        {
            if let Some(pid) = self.pid {
                send_signal_pg(pid, nix::sys::signal::Signal::SIGKILL);
            }
            ignore_cleanup_err(self.killer.kill());
        }

        #[cfg(not(any(windows, unix)))]
        {
            ignore_cleanup_err(self.killer.kill());
        }
    }
}

impl Drop for PtyProcessHandle {
    fn drop(&mut self) {
        if !self.terminated {
            self.terminate_tree_immediate();
        }
    }
}

/// 启动阶段中途出错时强制清理已派生子进程与 PTY 主句柄，并回收 child 避免 Unix 僵尸进程。
pub(crate) fn cleanup_failed_spawn(
    mut proc_handle: PtyProcessHandle,
    mut child: Box<dyn Child + Send + Sync>,
    master: Box<dyn portable_pty::MasterPty + Send>,
) {
    proc_handle.terminate_tree_immediate();
    drop(master);
    ignore_cleanup_err(child.wait());
}

#[cfg(windows)]
fn attach_windows_job(
    raw_handle: Option<std::os::windows::io::RawHandle>,
) -> Option<win32job::Job> {
    let handle = raw_handle?;
    let mut info = win32job::ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = win32job::Job::create_with_limit_info(&info).ok()?;
    job.assign_process(handle as isize).ok()?;
    Some(job)
}

#[cfg(windows)]
fn run_taskkill_sync(pid: u32) {
    use std::os::windows::process::CommandExt;
    use std::process::Stdio;

    ignore_cleanup_err(
        std::process::Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status(),
    );
}

#[cfg(unix)]
fn send_signal_pg(pid: u32, signal: nix::sys::signal::Signal) {
    if let Ok(raw_pid) = i32::try_from(pid)
        && raw_pid > 0
    {
        ignore_cleanup_err(nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(raw_pid),
            signal,
        ));
    }
}

#[cfg(unix)]
fn is_pg_alive(pid: u32) -> bool {
    let Ok(raw_pid) = i32::try_from(pid) else {
        return false;
    };
    if raw_pid <= 0 {
        return false;
    }
    matches!(
        nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(raw_pid),
            None::<nix::sys::signal::Signal>,
        ),
        Ok(()) | Err(nix::errno::Errno::EPERM)
    )
}

#[cfg(unix)]
fn terminate_unix_process_group(pid: u32) {
    send_signal_pg(pid, nix::sys::signal::Signal::SIGTERM);
    let deadline = Instant::now() + Duration::from_millis(200);
    while Instant::now() < deadline && is_pg_alive(pid) {
        std::thread::sleep(Duration::from_millis(20));
    }
    send_signal_pg(pid, nix::sys::signal::Signal::SIGKILL);
}
