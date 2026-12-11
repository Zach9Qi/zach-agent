//! 跨平台 PTY 子进程树托管与零孤儿回收（Windows ConPTY + Job Object + taskkill；Unix 进程组 SIGTERM -> 200ms -> SIGKILL）。

use std::time::Duration;
#[cfg(unix)]
use std::time::Instant;

use agent_core::ignore_cleanup_err;
use portable_pty::{Child, ChildKiller, MasterPty};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 跨平台进程树守卫：Windows 持有带 `KILL_ON_JOB_CLOSE` 的 Job Object，Unix 持有进程组 leader PID。
#[derive(Debug)]
pub(crate) struct PtyProcessHandle {
    pid: Option<u32>,
    killer: Box<dyn ChildKiller + Send + Sync>,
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
            #[cfg(windows)]
            job,
        }
    }

    #[must_use]
    pub(crate) fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// 终止整棵进程树（Windows：`taskkill /T /F` -> drop Job -> `killer.kill()`；Unix：`SIGTERM -> 200ms -> SIGKILL` -> `killer.kill()`）。
    pub(crate) fn terminate_tree(&mut self) {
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
}

impl Drop for PtyProcessHandle {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            drop(self.job.take());
        }
    }
}

/// 判断 PTY 当前前景进程组是否已归还给 shell 自身（防 Unix 子进程占终端时伪造 `633;D` 空闲）。
#[must_use]
pub(crate) fn is_foreground_idle(master: &(dyn MasterPty + Send), shell_pid: Option<u32>) -> bool {
    #[cfg(unix)]
    {
        let (Some(fg_pgid), Some(pid)) = (master.process_group_leader(), shell_pid) else {
            return true;
        };
        let Ok(shell_pgid) = i32::try_from(pid) else {
            return true;
        };
        fg_pgid == shell_pgid
    }
    #[cfg(not(unix))]
    {
        let _ = (master, shell_pid);
        true
    }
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

/// 生成单调毫秒时间戳，供运行中命令的 `started_at_ms` 字段使用。
#[must_use]
pub(crate) fn now_unix_ms() -> u64 {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or(Duration::ZERO);
    u64::try_from(dur.as_millis()).unwrap_or(u64::MAX)
}
