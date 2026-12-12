//! 跨平台 PTY 子进程树托管与零孤儿回收（Windows ConPTY + Job Object 原子终止 + 无 Job 时 taskkill 兜底；Unix 进程组 SIGTERM -> 200ms -> SIGKILL）。

#[cfg(windows)]
use std::path::Path;
#[cfg(all(windows, test))]
use std::sync::OnceLock;
#[cfg(windows)]
use std::sync::{Arc, Mutex};
#[cfg(all(windows, test))]
use std::thread::ThreadId;
#[cfg(unix)]
use std::time::{Duration, Instant};

use agent_core::ignore_cleanup_err;
#[cfg(windows)]
use agent_core::lock_unpoisoned;
use portable_pty::{Child, ChildKiller};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 跨平台进程树守卫：Windows 持有带 `KILL_ON_JOB_CLOSE` 的 Job Object，Unix 持有进程组 leader PID。
#[derive(Debug)]
pub(crate) struct PtyProcessHandle {
    pid: Option<u32>,
    killer: Option<Box<dyn ChildKiller + Send + Sync>>,
    terminated: bool,
    #[cfg(windows)]
    job: Option<win32job::Job>,
    /// 仅在 Job 绑定失败或 MSIX/WindowsApps 打包壳层（Desktop Bridge 会导致派生子进程脱离外层 Job）时启用 `taskkill /T /F` 兜底。
    #[cfg(windows)]
    taskkill_fallback: bool,
}

impl PtyProcessHandle {
    /// 接管刚通过 `portable-pty` 启动的子进程，并在 Windows 上立即绑定 `KILL_ON_JOB_CLOSE` Job Object。
    pub(crate) fn from_child(
        child: &(dyn Child + Send + Sync),
        shell_path: &std::path::Path,
    ) -> Self {
        let pid = child.process_id();
        let killer = Some(child.clone_killer());
        #[cfg(windows)]
        let job = attach_windows_job(child.as_raw_handle());
        #[cfg(windows)]
        let taskkill_fallback = job.is_none() || is_windows_appx_path(shell_path);
        #[cfg(not(windows))]
        let _ = shell_path;
        Self {
            pid,
            killer,
            terminated: false,
            #[cfg(windows)]
            job,
            #[cfg(windows)]
            taskkill_fallback,
        }
    }

    #[cfg(all(windows, test))]
    pub(crate) fn from_child_without_job_for_test(child: &(dyn Child + Send + Sync)) -> Self {
        Self {
            pid: child.process_id(),
            killer: Some(child.clone_killer()),
            terminated: false,
            job: None,
            taskkill_fallback: true,
        }
    }

    #[cfg(all(windows, test))]
    pub(crate) const fn has_windows_job(&self) -> bool {
        self.job.is_some()
    }

    /// 返回主动强杀是否需要依赖同步外部进程（仅 Windows 无 Job 或 MSIX/WindowsApps 兜底路径为 `true`）。
    pub(crate) const fn needs_blocking_fallback(&self) -> bool {
        #[cfg(windows)]
        {
            self.taskkill_fallback && self.pid.is_some()
        }
        #[cfg(not(windows))]
        {
            let _ = self;
            false
        }
    }

    /// 阻塞线程池内的进程树终止入口：
    /// - Windows：无论是否 `immediate`，有 Job 且非 MSIX 直接关闭 Job；需兜底时在关闭 ConPTY 前同步完成 `taskkill /T /F`；
    /// - Unix：`immediate` 直接 `SIGKILL`，否则走 `SIGTERM -> 200ms -> SIGKILL`。
    pub(crate) fn terminate_tree_in_blocking_context(&mut self, immediate: bool) {
        #[cfg(windows)]
        {
            let _ = immediate;
            self.terminate_tree();
        }
        #[cfg(not(windows))]
        {
            if immediate {
                self.terminate_tree_immediate();
            } else {
                self.terminate_tree();
            }
        }
    }

    /// 主进程已自然退出（`child.wait()` 返回）后的残余子树清扫：
    /// - Windows：关闭已绑定的 `KILL_ON_JOB_CLOSE` Job 原子终止逃逸孙进程，绝不对已退出 PID 同步拉起 `taskkill.exe`；
    /// - Unix：清扫进程组内残余后台孙进程（进程组已空时 0ms 直接返回）。
    pub(crate) fn terminate_after_child_exit(&mut self) {
        self.terminated = true;
        #[cfg(windows)]
        {
            drop(self.job.take());
            drop(self.killer.take());
        }

        #[cfg(unix)]
        {
            if let Some(pid) = self.pid {
                terminate_unix_process_group(pid);
            }
            drop(self.killer.take());
        }

        #[cfg(not(any(windows, unix)))]
        {
            drop(self.killer.take());
        }
    }

    /// 阻塞路径终止整棵进程树（Windows：非 MSIX 且已绑定 Job 时直接关闭 Job 原子终止，仅兜底路径先 `taskkill /T /F` 再关 Job；
    /// Unix：`SIGTERM -> 200ms -> SIGKILL` -> `killer.kill()`）。
    pub(crate) fn terminate_tree(&mut self) {
        self.terminated = true;
        #[cfg(windows)]
        {
            if self.taskkill_fallback
                && let Some(pid) = self.pid
            {
                run_taskkill_sync(pid);
            }
            drop(self.job.take());
            if let Some(mut killer) = self.killer.take() {
                ignore_cleanup_err(killer.kill());
            }
        }

        #[cfg(unix)]
        {
            if let Some(pid) = self.pid {
                terminate_unix_process_group(pid);
            }
            if let Some(mut killer) = self.killer.take() {
                ignore_cleanup_err(killer.kill());
            }
        }

        #[cfg(not(any(windows, unix)))]
        {
            if let Some(mut killer) = self.killer.take() {
                ignore_cleanup_err(killer.kill());
            }
        }
    }

    /// 非阻塞快速强杀路径（供 RAII `Drop` 调用，绝不在调用线程拉起同步子进程）：
    /// - Windows：非 MSIX 且已绑定 Job 时直接关闭 Job 原子终止；需兜底时卸载到后台线程先 `taskkill /T /F` 再关 Job；
    /// - Unix：直接向进程组发 `SIGKILL`。
    pub(crate) fn terminate_tree_immediate(&mut self) {
        self.terminated = true;
        #[cfg(windows)]
        {
            if !self.taskkill_fallback {
                drop(self.job.take());
                if let Some(mut killer) = self.killer.take() {
                    ignore_cleanup_err(killer.kill());
                }
            } else if let Some(pid) = self.pid {
                let resources = Arc::new(Mutex::new((self.job.take(), self.killer.take())));
                let resources_bg = Arc::clone(&resources);
                let spawned = std::thread::Builder::new()
                    .name("pty-taskkill".into())
                    .spawn(move || {
                        run_taskkill_sync(pid);
                        release_deferred_windows_resources(&resources_bg);
                    });
                if spawned.is_err() {
                    release_deferred_windows_resources(&resources);
                }
            } else {
                drop(self.job.take());
                if let Some(mut killer) = self.killer.take() {
                    ignore_cleanup_err(killer.kill());
                }
            }
        }

        #[cfg(unix)]
        {
            if let Some(pid) = self.pid {
                send_signal_pg(pid, nix::sys::signal::Signal::SIGKILL);
            }
            if let Some(mut killer) = self.killer.take() {
                ignore_cleanup_err(killer.kill());
            }
        }

        #[cfg(not(any(windows, unix)))]
        {
            if let Some(mut killer) = self.killer.take() {
                ignore_cleanup_err(killer.kill());
            }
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
    proc_handle.terminate_tree_in_blocking_context(true);
    drop(master);
    ignore_cleanup_err(child.wait());
}

#[cfg(windows)]
type DeferredWindowsResources = Mutex<(
    Option<win32job::Job>,
    Option<Box<dyn ChildKiller + Send + Sync>>,
)>;

#[cfg(windows)]
fn release_deferred_windows_resources(resources: &DeferredWindowsResources) {
    let (job, killer) = {
        let mut guard = lock_unpoisoned(resources);
        (guard.0.take(), guard.1.take())
    };
    drop(job);
    if let Some(mut k) = killer {
        ignore_cleanup_err(k.kill());
    }
}

/// 检测 Windows 可执行路径是否位于 MSIX/Store `WindowsApps` 目录。
/// Desktop Bridge 打包应用运行于系统级 AppX Job，其派生子进程会静默脱离外层自定义 Job，
/// 因此主动强杀时须在关闭 Job 前先按父子进程树运行 `taskkill /T /F`。
#[cfg(windows)]
pub(crate) fn is_windows_appx_path(path: &Path) -> bool {
    path.components().any(|component| {
        component
            .as_os_str()
            .to_str()
            .is_some_and(|seg| seg.eq_ignore_ascii_case("WindowsApps"))
    })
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

#[cfg(all(windows, test))]
#[derive(Debug, Clone)]
pub(crate) struct TaskkillCallRecord {
    pub(crate) thread_id: ThreadId,
    pub(crate) thread_name: Option<String>,
}

#[cfg(all(windows, test))]
static TASKKILL_CALLS: OnceLock<Mutex<Vec<(u32, TaskkillCallRecord)>>> = OnceLock::new();

#[cfg(all(windows, test))]
pub(crate) fn taskkill_calls_for_pid(pid: u32) -> Vec<ThreadId> {
    taskkill_call_records_for_pid(pid)
        .into_iter()
        .map(|rec| rec.thread_id)
        .collect()
}

#[cfg(all(windows, test))]
pub(crate) fn taskkill_call_records_for_pid(pid: u32) -> Vec<TaskkillCallRecord> {
    let log = TASKKILL_CALLS.get_or_init(|| Mutex::new(Vec::new()));
    lock_unpoisoned(log)
        .iter()
        .filter(|(recorded_pid, _)| *recorded_pid == pid)
        .map(|(_, rec)| rec.clone())
        .collect()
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

    #[cfg(test)]
    {
        let current = std::thread::current();
        let log = TASKKILL_CALLS.get_or_init(|| Mutex::new(Vec::new()));
        lock_unpoisoned(log).push((
            pid,
            TaskkillCallRecord {
                thread_id: current.id(),
                thread_name: current.name().map(ToOwned::to_owned),
            },
        ));
    }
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
