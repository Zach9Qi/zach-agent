//! 按 `ShellKind` 构造 shell 启动命令（ADR-0022 第 3 节）、进程树清理策略与 RAII `ProcessTreeGuard`。

use std::ffi::OsString;
use std::future::Future;
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use agent_core::ignore_cleanup_err;
#[cfg(windows)]
use agent_core::lock_unpoisoned;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use tokio::process::{Child, Command};

use crate::shell::{ResolvedShell, ShellKind, git_bash_root_from_exe, windows_join};

/// 单条命令允许的最大 UTF-16 码元数（编码后命令行低于 `CreateProcess` 的 32,767 上限）。
pub const MAX_COMMAND_UTF16_UNITS: usize = 8_192;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
#[cfg(windows)]
const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

/// 进程树清理后端抽象（生产使用 `SystemTreeKiller`，单测注入记录器验证 `disarm` 与清理顺序）。
pub(crate) trait TreeKiller: Send + Sync {
    /// 同步终止整棵进程树（用于 `Drop` 路径）。
    fn kill_tree_sync(&self, pid: u32);
    /// 异步终止整棵进程树并回收子进程句柄（用于超时与协作式取消路径）。
    fn kill_tree_async<'a>(
        &'a self,
        pid: u32,
        child: &'a mut Child,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;
}

/// 真实操作系统进程树清理器。
///
/// Windows 侧为子进程挂载带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的 Job Object：关闭句柄即可
/// 原子终止整棵子树（覆盖 MSYS2 / Git Bash `fork+exec` 导致的 Win32 父 PID 断链子进程），并保留
/// `taskkill /T /F` 兜底覆盖 `spawn` 至 `assign_process` 极短窗口。
#[derive(Debug, Default)]
pub(crate) struct SystemTreeKiller {
    #[cfg(windows)]
    job: std::sync::Mutex<Option<win32job::Job>>,
}

#[cfg(windows)]
fn attach_windows_job(child: &Child) -> Option<win32job::Job> {
    let handle = child.raw_handle()?;
    let mut info = win32job::ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = win32job::Job::create_with_limit_info(&info).ok()?;
    job.assign_process(handle as isize).ok()?;
    Some(job)
}

#[cfg(windows)]
impl SystemTreeKiller {
    fn close_job(&self) {
        drop(lock_unpoisoned(&self.job).take());
    }
}

#[cfg(unix)]
fn send_signal_process_group(pid: u32, signal: nix::sys::signal::Signal) {
    if let Ok(raw_pid) = i32::try_from(pid)
        && raw_pid > 0
    {
        ignore_cleanup_err(nix::sys::signal::killpg(
            nix::unistd::Pid::from_raw(raw_pid),
            signal,
        ));
    }
}

#[cfg(windows)]
fn run_taskkill_sync(pid: u32) {
    use std::os::windows::process::CommandExt;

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

#[cfg(windows)]
async fn run_taskkill_async(pid: u32) {
    use std::os::windows::process::CommandExt;

    let mut std_cmd = std::process::Command::new("taskkill");
    std_cmd
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    let mut cmd = Command::from(std_cmd);
    cmd.kill_on_drop(true);
    ignore_cleanup_err(tokio::time::timeout(Duration::from_secs(5), cmd.status()).await);
}

impl TreeKiller for SystemTreeKiller {
    fn kill_tree_sync(&self, pid: u32) {
        #[cfg(windows)]
        {
            // 先按存活父子链 taskkill /T /F（覆盖 MSIX / ShellExecute 等脱离 Job 的子进程），
            // 再关闭带 KILL_ON_JOB_CLOSE 的 Job Object 清扫 MSYS2 fork+exec 断链子进程。
            run_taskkill_sync(pid);
            self.close_job();
        }
        #[cfg(unix)]
        {
            send_signal_process_group(pid, nix::sys::signal::Signal::SIGKILL);
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = pid;
        }
    }

    fn kill_tree_async<'a>(
        &'a self,
        pid: u32,
        child: &'a mut Child,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            #[cfg(windows)]
            {
                // Windows 严格先 taskkill /T /F 清理存活父子链（防止先杀父进程导致未入 Job 的子进程脱链），
                // 再关闭带 KILL_ON_JOB_CLOSE 的 Job Object 清扫 MSYS2 fork+exec 断链子进程，最后回收父进程句柄。
                run_taskkill_async(pid).await;
                self.close_job();
                ignore_cleanup_err(child.start_kill());
                ignore_cleanup_err(
                    tokio::time::timeout(Duration::from_secs(2), child.wait()).await,
                );
            }
            #[cfg(unix)]
            {
                // Unix 保持父进程未提前回收（防止 PID/PGID 被操作系统复用）：
                // 先向独立进程组发 SIGTERM 并等待 200ms 优雅退出窗口，随后无条件补发 SIGKILL
                // 彻底清除忽略 SIGTERM 的孙进程，最后再 start_kill 兜底并 wait 回收父进程。
                send_signal_process_group(pid, nix::sys::signal::Signal::SIGTERM);
                tokio::time::sleep(Duration::from_millis(200)).await;
                send_signal_process_group(pid, nix::sys::signal::Signal::SIGKILL);
                ignore_cleanup_err(child.start_kill());
                ignore_cleanup_err(
                    tokio::time::timeout(Duration::from_secs(2), child.wait()).await,
                );
            }
            #[cfg(not(any(unix, windows)))]
            {
                let _ = pid;
                ignore_cleanup_err(child.start_kill());
                ignore_cleanup_err(
                    tokio::time::timeout(Duration::from_secs(2), child.wait()).await,
                );
            }
        })
    }
}

/// 托管子进程生命周期的 RAII 守卫：
/// - 正常退出回收完成时在同一轮询帧立刻 `disarm()`，确保后续 `Drop` 不误杀已释放并可能复用的 PID；
/// - 发生 `race_cancel` Future 立即丢弃或异常提前返回时，`Drop` 同步终止整棵进程树。
#[derive(Debug)]
pub(crate) struct ProcessTreeGuard<K: TreeKiller = SystemTreeKiller> {
    pid: Option<u32>,
    child: Option<Child>,
    armed: bool,
    killer: K,
}

impl ProcessTreeGuard<SystemTreeKiller> {
    /// 以默认操作系统清理器接管刚启动的子进程。
    #[must_use]
    pub(crate) fn new(child: Child) -> Self {
        #[cfg(windows)]
        let killer = SystemTreeKiller {
            job: std::sync::Mutex::new(attach_windows_job(&child)),
        };
        #[cfg(not(windows))]
        let killer = SystemTreeKiller {};
        Self::with_killer(child, killer)
    }
}

impl<K: TreeKiller> ProcessTreeGuard<K> {
    /// 以指定清理器接管子进程（便于单测验证顺序与 `disarm`）。
    #[must_use]
    pub(crate) fn with_killer(child: Child, killer: K) -> Self {
        let pid = child.id();
        Self {
            pid,
            child: Some(child),
            armed: true,
            killer,
        }
    }

    /// 显式解除清理武装（幂等）。
    pub(crate) fn disarm(&mut self) {
        self.armed = false;
    }

    /// 返回当前是否仍处于武装态。
    #[cfg(test)]
    #[must_use]
    pub(crate) const fn is_armed(&self) -> bool {
        self.armed
    }

    /// 正常等待子进程退出并在回收完成的同一轮询帧立即 `disarm()`（中间无 `.await` 挂起点）。
    pub(crate) async fn wait_normal(&mut self) -> io::Result<ExitStatus> {
        let Some(child) = self.child.as_mut() else {
            return Err(io::Error::other("子进程句柄已被消费"));
        };
        let status = child.wait().await?;
        self.disarm();
        Ok(status)
    }

    /// 异步路径（超时或协作式取消）清理整棵进程树，待终止与回收完成后再解除武装；
    /// 若异步清理中途被 `race_cancel` 丢弃，`armed` 仍为 `true`，由 `Drop` 同步兜底。
    pub(crate) async fn terminate_async(&mut self) {
        if !self.armed {
            return;
        }
        if let (Some(pid), Some(child)) = (self.pid, self.child.as_mut()) {
            self.killer.kill_tree_async(pid, child).await;
        } else if let Some(child) = self.child.as_mut() {
            ignore_cleanup_err(child.start_kill());
            ignore_cleanup_err(tokio::time::timeout(Duration::from_secs(2), child.wait()).await);
        }
        self.disarm();
    }
}

impl<K: TreeKiller> Drop for ProcessTreeGuard<K> {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        // 严格先按 PID 终止整棵进程树（Windows taskkill /T /F；Unix killpg SIGKILL），
        // 再调用 start_kill 与 try_wait 回收父进程句柄；随后 Rust 释放 `self.child` 触发 kill_on_drop 兜底。
        if let Some(pid) = self.pid {
            self.killer.kill_tree_sync(pid);
        }
        if let Some(child) = self.child.as_mut() {
            ignore_cleanup_err(child.start_kill());
            ignore_cleanup_err(child.try_wait());
        }
    }
}

/// PowerShell 前导段：关闭进度记录（避免 `#< CLIXML` 写进 stderr），输出编码设为无 BOM UTF-8；
/// 无控制台时 `[Console]::OutputEncoding` 赋值会抛错，放进 `try` 后清空 `$Error` 避免污染收尾段判定。
const POWERSHELL_PRELUDE: &str = "$ProgressPreference = 'SilentlyContinue'\n\
$OutputEncoding = [System.Text.UTF8Encoding]::new($false)\n\
try { [Console]::OutputEncoding = $OutputEncoding } catch {}\n\
$Error.Clear()";

/// PowerShell 收尾段：另起一行，先保存 `$?`、最近错误记录与 `$LASTEXITCODE`（避免判断语句改写 `$?` 或污染 `$Error`）：
/// - `$?` 为真时退出 0；
/// - Windows PowerShell 5.1 在原生命令使用 `2>&1` 写 stderr 时会把输出包成 `NativeCommandError`/`NativeCommandErrorMessage`
///   并置 `$? = $false`，此时应按原生退出码 `$LASTEXITCODE` 收口（为 0 则退出 0，非 0 则原样透传）；
/// - 末尾存在非原生错误记录（如 `cmd /c exit 7; Get-Item does-not-exist`）时一律退出 1，不误用前一条原生命令遗留的 `$LASTEXITCODE`；
/// - 其余失败场景有非零原生退出码则原样透传，否则退出 1。
const POWERSHELL_EPILOGUE: &str = "$zachAgentOk = $?\n\
$zachAgentErr = if ($Error.Count -gt 0) { $Error[0] } else { $null }\n\
$zachAgentCode = Get-Variable -Name LASTEXITCODE -ValueOnly -ErrorAction Ignore\n\
if ($zachAgentOk) { exit 0 }\n\
if ($zachAgentErr -is [System.Management.Automation.ErrorRecord] -and $zachAgentErr.FullyQualifiedErrorId -in 'NativeCommandError','NativeCommandErrorMessage','NativeCommandExitException') { if ($zachAgentCode -is [int]) { exit $zachAgentCode }; exit 1 }\n\
if ($zachAgentErr -ne $null) { exit 1 }\n\
if ($zachAgentCode -is [int] -and $zachAgentCode -ne 0) { exit $zachAgentCode }\n\
exit 1";

/// 拼出 `-EncodedCommand` 解码前的完整脚本：前导段、用户命令原文（独立成行）、收尾段。
#[must_use]
fn powershell_script(command: &str) -> String {
    format!("{POWERSHELL_PRELUDE}\n{command}\n{POWERSHELL_EPILOGUE}")
}

/// Git Bash 用于传递原始用户命令的环境变量名（固定脚本读出后立即 `unset` 再 `eval`）。
pub(crate) const GIT_BASH_COMMAND_ENV: &str = "ZACH_AGENT_COMMAND";

/// Git Bash 固定启动脚本：避免用户命令经过 MSYS2 Windows 命令行切分与通配展开。
pub(crate) const GIT_BASH_LAUNCH_SCRIPT: &str =
    r#"__zach_cmd=$ZACH_AGENT_COMMAND; unset ZACH_AGENT_COMMAND; eval -- "$__zach_cmd""#;

/// 按 shell 种类返回启动参数（不含可执行文件本身）：
/// - PowerShell：`-NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -OutputFormat Text -EncodedCommand <base64>`
/// - Git Bash：`--noprofile --norc -c <固定脚本>`（用户命令走 `ZACH_AGENT_COMMAND` 环境变量）
/// - `/bin/sh`：`-c <command>`
/// - `bash`：`--noprofile --norc -c <command>`
/// - `zsh`：`-f -c <command>`
#[must_use]
pub(crate) fn shell_launch_args(kind: ShellKind, command: &str) -> Vec<String> {
    match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            let utf16le: Vec<u8> = powershell_script(command)
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            [
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "RemoteSigned",
                "-OutputFormat",
                "Text",
                "-EncodedCommand",
            ]
            .into_iter()
            .map(str::to_owned)
            .chain(std::iter::once(BASE64_STANDARD.encode(utf16le)))
            .collect()
        }
        ShellKind::GitBash => vec![
            "--noprofile".to_owned(),
            "--norc".to_owned(),
            "-c".to_owned(),
            GIT_BASH_LAUNCH_SCRIPT.to_owned(),
        ],
        ShellKind::Sh => vec!["-c".to_owned(), command.to_owned()],
        ShellKind::Bash => vec![
            "--noprofile".to_owned(),
            "--norc".to_owned(),
            "-c".to_owned(),
            command.to_owned(),
        ],
        ShellKind::Zsh => vec!["-f".to_owned(), "-c".to_owned(), command.to_owned()],
    }
}

/// 针对指定 shell 加工已脱敏的环境变量（Git Bash 前置 `<root>\usr\bin`、`<root>\mingw64\bin` 并注入 `ZACH_AGENT_COMMAND`）。
#[must_use]
pub(crate) fn prepare_shell_env(
    shell: &ResolvedShell,
    command: &str,
    mut sanitized_env: Vec<(OsString, OsString)>,
) -> Vec<(OsString, OsString)> {
    if shell.kind != ShellKind::GitBash {
        return sanitized_env;
    }

    // 移除宿主可能遗留的同名键，确保本次命令文本以单一条目准确传递给固定启动脚本。
    sanitized_env.retain(|(key, _)| {
        !key.to_string_lossy()
            .eq_ignore_ascii_case(GIT_BASH_COMMAND_ENV)
    });

    if let Some(root) = git_bash_root_from_exe(&shell.path) {
        let mut existing_path: Option<OsString> = None;
        sanitized_env.retain(|(key, val)| {
            if key.to_string_lossy().eq_ignore_ascii_case("PATH") {
                if !val.is_empty() {
                    match existing_path.as_mut() {
                        Some(acc) => {
                            acc.push(";");
                            acc.push(val);
                        }
                        None => existing_path = Some(val.clone()),
                    }
                }
                false
            } else {
                true
            }
        });

        let mut merged_path = OsString::new();
        merged_path.push(windows_join(&root, r"usr\bin").into_os_string());
        merged_path.push(";");
        merged_path.push(windows_join(&root, r"mingw64\bin").into_os_string());
        if let Some(old_path) = existing_path
            && !old_path.is_empty()
        {
            merged_path.push(";");
            merged_path.push(old_path);
        }
        sanitized_env.push((OsString::from("PATH"), merged_path));
    }

    sanitized_env.push((
        OsString::from(GIT_BASH_COMMAND_ENV),
        OsString::from(command),
    ));
    sanitized_env
}

/// 校验命令长度不超过 [`MAX_COMMAND_UTF16_UNITS`]，超限返回中文原因（不拉起进程）。
pub(crate) fn check_command_length(command: &str) -> Result<(), String> {
    let units = command.encode_utf16().count();
    if units > MAX_COMMAND_UTF16_UNITS {
        return Err(format!(
            "命令过长：{units} 个 UTF-16 码元，超过上限 {MAX_COMMAND_UTF16_UNITS}，请拆分命令或改写为脚本文件后执行"
        ));
    }
    Ok(())
}

/// 按本轮 shell 快照构造启动命令（以绝对路径拉起，不经 `PATH` 查找）。
#[must_use]
pub(crate) fn build_shell_command(
    shell: &ResolvedShell,
    command: &str,
    cwd: &Path,
    sanitized_env: Vec<(OsString, OsString)>,
) -> Command {
    let mut std_cmd = std::process::Command::new(&shell.path);
    std_cmd.args(shell_launch_args(shell.kind, command));

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        std_cmd.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        std_cmd.process_group(0);
    }

    let env_for_shell = prepare_shell_env(shell, command, sanitized_env);
    std_cmd
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .envs(env_for_shell);

    let mut cmd = Command::from(std_cmd);
    cmd.kill_on_drop(true);
    cmd
}

/// 格式化进程退出状态并返回 `(状态头文本, is_error)`。
#[must_use]
pub(crate) fn format_exit_status(status: ExitStatus) -> (String, bool) {
    if let Some(code) = status.code() {
        return (format!("exit_code: {code}"), code != 0);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;

        if let Some(signal) = status.signal() {
            return (format!("terminated_by_signal: {signal}"), true);
        }
    }

    ("exit_code: unknown".to_owned(), true)
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;

    use super::{
        GIT_BASH_COMMAND_ENV, GIT_BASH_LAUNCH_SCRIPT, MAX_COMMAND_UTF16_UNITS, ProcessTreeGuard,
        TreeKiller, check_command_length, prepare_shell_env, shell_launch_args,
    };
    use crate::shell::{ResolvedShell, ShellKind};

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum MockKillEvent {
        SyncTree { pid: u32, alive_before_kill: bool },
        AsyncTree { pid: u32, alive_before_kill: bool },
    }

    #[derive(Debug, Clone, Default)]
    struct RecordingKiller {
        events: Arc<Mutex<Vec<MockKillEvent>>>,
    }

    impl RecordingKiller {
        fn events(&self) -> Vec<MockKillEvent> {
            self.events.lock().expect("events lock").clone()
        }
    }

    #[cfg(windows)]
    fn test_pid_is_alive(pid: u32) -> bool {
        use std::os::windows::process::CommandExt;

        let output = std::process::Command::new("tasklist")
            .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
            .creation_flags(0x0800_0000)
            .output()
            .expect("调用 tasklist 查询进程失败");
        String::from_utf8_lossy(&output.stdout).contains(&format!("\"{pid}\""))
    }

    #[cfg(unix)]
    fn test_pid_is_alive(pid: u32) -> bool {
        let Ok(raw_pid) = i32::try_from(pid) else {
            return false;
        };
        if raw_pid <= 0 {
            return false;
        }
        matches!(
            nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(raw_pid),
                None::<nix::sys::signal::Signal>,
            ),
            Ok(()) | Err(nix::errno::Errno::EPERM)
        )
    }

    impl TreeKiller for RecordingKiller {
        fn kill_tree_sync(&self, pid: u32) {
            let alive_before_kill = test_pid_is_alive(pid);
            self.events
                .lock()
                .expect("events lock")
                .push(MockKillEvent::SyncTree {
                    pid,
                    alive_before_kill,
                });
        }

        fn kill_tree_async<'a>(
            &'a self,
            pid: u32,
            child: &'a mut tokio::process::Child,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'a>> {
            let events = Arc::clone(&self.events);
            Box::pin(async move {
                let alive_before_kill = matches!(child.try_wait(), Ok(None));
                events
                    .lock()
                    .expect("events lock")
                    .push(MockKillEvent::AsyncTree {
                        pid,
                        alive_before_kill,
                    });
                let _ = child.start_kill();
                let _ = child.wait().await;
            })
        }
    }

    fn spawn_fast_child() -> tokio::process::Child {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut std_cmd = std::process::Command::new("ping.exe");
            std_cmd
                .args(["-n", "1", "127.0.0.1"])
                .creation_flags(0x0800_0000)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            tokio::process::Command::from(std_cmd)
                .spawn()
                .expect("拉起快速退出子进程失败")
        }
        #[cfg(unix)]
        {
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.args(["-c", "exit 0"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            cmd.spawn().expect("拉起快速退出子进程失败")
        }
    }

    fn spawn_sleeping_child() -> tokio::process::Child {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            let mut std_cmd = std::process::Command::new("ping.exe");
            std_cmd
                .args(["-n", "20", "127.0.0.1"])
                .creation_flags(0x0800_0000)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let mut cmd = tokio::process::Command::from(std_cmd);
            cmd.kill_on_drop(true);
            cmd.spawn().expect("拉起长睡眠子进程失败")
        }
        #[cfg(unix)]
        {
            let mut cmd = tokio::process::Command::new("/bin/sh");
            cmd.args(["-c", "exec sleep 20"])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .kill_on_drop(true);
            cmd.spawn().expect("拉起长睡眠子进程失败")
        }
    }

    #[tokio::test]
    async fn normal_exit_disarms_guard_and_drop_does_not_kill() {
        let killer = RecordingKiller::default();
        let child = spawn_fast_child();
        let mut guard = ProcessTreeGuard::with_killer(child, killer.clone());
        assert!(guard.is_armed());

        let status = guard.wait_normal().await.expect("等待正常退出失败");
        assert!(status.success());
        assert!(!guard.is_armed(), "正常回收后必须立即解除武装");

        drop(guard);
        assert!(
            killer.events().is_empty(),
            "正常退出并 disarm 后 Drop 绝不能调用进程树清理"
        );
    }

    #[tokio::test]
    async fn dropping_armed_guard_invokes_sync_tree_kill_before_killing_parent() {
        let killer = RecordingKiller::default();
        let child = spawn_sleeping_child();
        let pid = child.id().expect("子进程应存在 PID");
        let guard = ProcessTreeGuard::with_killer(child, killer.clone());
        assert!(guard.is_armed());

        drop(guard);
        assert_eq!(
            killer.events(),
            vec![MockKillEvent::SyncTree {
                pid,
                alive_before_kill: true,
            }],
            "Drop 必须先执行整棵进程树清理，此时父进程尚未被 start_kill/wait 终止"
        );
    }

    #[tokio::test]
    async fn async_termination_kills_once_before_parent_wait_and_disarms_before_drop() {
        let killer = RecordingKiller::default();
        let child = spawn_sleeping_child();
        let pid = child.id().expect("子进程应存在 PID");
        let mut guard = ProcessTreeGuard::with_killer(child, killer.clone());

        guard.terminate_async().await;
        assert!(!guard.is_armed(), "异步清理完成后必须解除武装");

        drop(guard);
        assert_eq!(
            killer.events(),
            vec![MockKillEvent::AsyncTree {
                pid,
                alive_before_kill: true,
            }]
        );
    }

    fn decode_script(args: &[String]) -> String {
        let encoded = args.last().expect("参数序列不能为空");
        let bytes = BASE64_STANDARD.decode(encoded).expect("Base64 解码失败");
        let (chunks, remainder) = bytes.as_chunks::<2>();
        assert!(remainder.is_empty(), "UTF-16LE 字节数必须为偶数");
        let units: Vec<u16> = chunks
            .iter()
            .map(|&pair| u16::from_le_bytes(pair))
            .collect();
        String::from_utf16(&units).expect("UTF-16LE 解码失败")
    }

    #[test]
    fn powershell_launch_args_are_fixed_and_carry_user_command_verbatim_on_its_own_line() {
        let command = "Write-Output \"双引号\" 'single' `tick $env:PATH # 中文注释";
        for kind in [ShellKind::Pwsh, ShellKind::WindowsPowerShell] {
            let args = shell_launch_args(kind, command);
            assert_eq!(
                &args[..8],
                [
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "RemoteSigned",
                    "-OutputFormat",
                    "Text",
                    "-EncodedCommand",
                ]
            );
            assert_eq!(args.len(), 9);
            let script = decode_script(&args);
            let lines: Vec<&str> = script.lines().collect();
            let user_line = lines
                .iter()
                .position(|line| *line == command)
                .expect("用户命令原文必须独立成行");
            assert!(user_line > 0, "用户命令之前必须有前导段");
            assert!(
                lines[user_line + 1].starts_with("$zachAgentOk = $?"),
                "收尾段必须另起一行，先保存 `$?`"
            );
            assert!(script.contains("$ProgressPreference = 'SilentlyContinue'"));
        }
        assert_eq!(
            shell_launch_args(ShellKind::Sh, "echo 'hi'"),
            vec!["-c".to_owned(), "echo 'hi'".to_owned()]
        );
    }

    /// T-068 A3：Git Bash、bash、zsh 启动参数与 Git Bash 环境变量纯函数。
    #[test]
    fn git_bash_bash_and_zsh_launch_args_and_env_follow_adr_0022() {
        let user_cmd = r#"printf '%s|' "a  b" 'c*d' 'e\f' "中文""#;
        let git_args = shell_launch_args(ShellKind::GitBash, user_cmd);
        assert_eq!(
            git_args,
            vec![
                "--noprofile".to_owned(),
                "--norc".to_owned(),
                "-c".to_owned(),
                GIT_BASH_LAUNCH_SCRIPT.to_owned(),
            ]
        );
        assert!(
            git_args
                .iter()
                .all(|arg| !arg.contains("中文") && !arg.contains("c*d")),
            "Git Bash 命令行不得包含用户命令：{git_args:?}"
        );

        let git_shell = ResolvedShell::new(ShellKind::GitBash, r"D:\Tools\Git\bin\bash.exe");
        let prepared = prepare_shell_env(
            &git_shell,
            user_cmd,
            vec![
                ("Path".into(), r"C:\Windows\System32".into()),
                ("ZACH_AGENT_COMMAND".into(), "stale-host-cmd".into()),
                ("CI".into(), "true".into()),
            ],
        );
        let cmd_entries: Vec<_> = prepared
            .iter()
            .filter(|(k, _)| {
                k.to_string_lossy()
                    .eq_ignore_ascii_case(GIT_BASH_COMMAND_ENV)
            })
            .collect();
        assert_eq!(cmd_entries.len(), 1, "必须恰好存在一条 ZACH_AGENT_COMMAND");
        assert_eq!(cmd_entries[0].1.to_string_lossy(), user_cmd);

        let path_entries: Vec<_> = prepared
            .iter()
            .filter(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case("PATH"))
            .collect();
        assert_eq!(path_entries.len(), 1, "PATH 合并后只应保留一条");
        assert_eq!(
            path_entries[0].1.to_string_lossy(),
            r"D:\Tools\Git\usr\bin;D:\Tools\Git\mingw64\bin;C:\Windows\System32"
        );

        assert_eq!(
            shell_launch_args(ShellKind::Bash, "echo $BASH_VERSION"),
            vec![
                "--noprofile".to_owned(),
                "--norc".to_owned(),
                "-c".to_owned(),
                "echo $BASH_VERSION".to_owned(),
            ]
        );
        assert_eq!(
            shell_launch_args(ShellKind::Zsh, "echo $ZSH_VERSION"),
            vec![
                "-f".to_owned(),
                "-c".to_owned(),
                "echo $ZSH_VERSION".to_owned(),
            ]
        );
    }

    #[test]
    fn command_length_limit_counts_utf16_units() {
        assert!(check_command_length(&"a".repeat(MAX_COMMAND_UTF16_UNITS)).is_ok());
        let err = check_command_length(&"a".repeat(MAX_COMMAND_UTF16_UNITS + 1))
            .expect_err("超长命令必须被拒绝");
        assert!(err.contains("命令过长"));
        // 中文字符各占 1 个 UTF-16 码元，补充平面字符占 2 个。
        assert!(check_command_length(&"中".repeat(MAX_COMMAND_UTF16_UNITS)).is_ok());
        assert!(
            check_command_length(&"\u{1F600}".repeat(MAX_COMMAND_UTF16_UNITS / 2 + 1)).is_err()
        );
    }
}
