//! 按 `ShellKind` 构造 shell 启动命令（ADR-0022 第 3 节）、进程树清理策略与 RAII `ProcessTreeGuard`。

use std::ffi::OsString;
use std::io;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use agent_core::ignore_cleanup_err;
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

#[cfg(windows)]
fn attach_windows_job(child: &Child) -> Option<win32job::Job> {
    let handle = child.raw_handle()?;
    let mut info = win32job::ExtendedLimitInfo::new();
    info.limit_kill_on_job_close();
    let job = win32job::Job::create_with_limit_info(&info).ok()?;
    job.assign_process(handle as isize).ok()?;
    Some(job)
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

#[cfg(windows)]
fn kill_tree_sync_os(pid: u32, job: &mut Option<win32job::Job>) {
    // 先按存活父子链 taskkill /T /F（覆盖 MSIX / ShellExecute 等脱离 Job 的子进程），
    // 再关闭带 KILL_ON_JOB_CLOSE 的 Job Object 清扫 MSYS2 fork+exec 断链子进程。
    run_taskkill_sync(pid);
    drop(job.take());
}

#[cfg(unix)]
fn kill_tree_sync_os(pid: u32) {
    send_signal_process_group(pid, nix::sys::signal::Signal::SIGKILL);
}

#[cfg(not(any(unix, windows)))]
fn kill_tree_sync_os(_pid: u32) {}

#[cfg(windows)]
async fn kill_tree_async_os(pid: u32, child: &mut Child, job: &mut Option<win32job::Job>) {
    // Windows 严格先 taskkill /T /F 清理存活父子链（防止先杀父进程导致未入 Job 的子进程脱链），
    // 再关闭带 KILL_ON_JOB_CLOSE 的 Job Object 清扫 MSYS2 fork+exec 断链子进程，最后回收父进程句柄。
    run_taskkill_async(pid).await;
    drop(job.take());
    ignore_cleanup_err(child.start_kill());
    ignore_cleanup_err(tokio::time::timeout(Duration::from_secs(2), child.wait()).await);
}

#[cfg(unix)]
async fn kill_tree_async_os(pid: u32, child: &mut Child) {
    // Unix 保持父进程未提前回收（防止 PID/PGID 被操作系统复用）：
    // 先向独立进程组发 SIGTERM 并等待 200ms 优雅退出窗口，随后无条件补发 SIGKILL
    // 彻底清除忽略 SIGTERM 的孙进程，最后再 start_kill 兜底并 wait 回收父进程。
    send_signal_process_group(pid, nix::sys::signal::Signal::SIGTERM);
    tokio::time::sleep(Duration::from_millis(200)).await;
    send_signal_process_group(pid, nix::sys::signal::Signal::SIGKILL);
    ignore_cleanup_err(child.start_kill());
    ignore_cleanup_err(tokio::time::timeout(Duration::from_secs(2), child.wait()).await);
}

#[cfg(not(any(unix, windows)))]
async fn kill_tree_async_os(_pid: u32, child: &mut Child) {
    ignore_cleanup_err(child.start_kill());
    ignore_cleanup_err(tokio::time::timeout(Duration::from_secs(2), child.wait()).await);
}

/// 托管子进程生命周期的 RAII 守卫：
/// - 正常退出回收完成时在同一轮询帧立刻 `disarm()`，确保后续 `Drop` 不误杀已释放并可能复用的 PID；
/// - 发生 `race_cancel` Future 立即丢弃或异常提前返回时，`Drop` 同步终止整棵进程树；
/// - Windows 侧为子进程挂载带 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` 的 Job Object：关闭句柄即可
///   原子终止整棵子树（覆盖 MSYS2 / Git Bash `fork+exec` 导致的 Win32 父 PID 断链子进程），并保留
///   `taskkill /T /F` 兜底覆盖 `spawn` 至 `assign_process` 极短窗口。
#[derive(Debug)]
pub(crate) struct ProcessTreeGuard {
    pid: Option<u32>,
    child: Option<Child>,
    armed: bool,
    #[cfg(windows)]
    job: Option<win32job::Job>,
    #[cfg(test)]
    test_hook: Option<tests::KillTestHook>,
}

impl ProcessTreeGuard {
    /// 以默认操作系统清理策略接管刚启动的子进程。
    #[must_use]
    pub(crate) fn new(child: Child) -> Self {
        let pid = child.id();
        #[cfg(windows)]
        let job = attach_windows_job(&child);
        Self {
            pid,
            child: Some(child),
            armed: true,
            #[cfg(windows)]
            job,
            #[cfg(test)]
            test_hook: None,
        }
    }

    /// 显式解除清理武装（幂等）。
    pub(crate) fn disarm(&mut self) {
        self.armed = false;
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
            #[cfg(test)]
            if let Some(hook) = &self.test_hook {
                hook.kill_tree_async(pid, child).await;
                self.disarm();
                return;
            }
            kill_tree_async_os(
                pid,
                child,
                #[cfg(windows)]
                &mut self.job,
            )
            .await;
        } else if let Some(child) = self.child.as_mut() {
            ignore_cleanup_err(child.start_kill());
            ignore_cleanup_err(tokio::time::timeout(Duration::from_secs(2), child.wait()).await);
        }
        self.disarm();
    }
}

impl Drop for ProcessTreeGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        // 严格先按 PID 终止整棵进程树（Windows taskkill /T /F；Unix killpg SIGKILL），
        // 再调用 start_kill 与 try_wait 回收父进程句柄；随后 Rust 释放 `self.child` 触发 kill_on_drop 兜底。
        if let Some(pid) = self.pid {
            #[cfg(test)]
            if let Some(hook) = &self.test_hook {
                hook.kill_tree_sync(pid);
                if let Some(child) = self.child.as_mut() {
                    ignore_cleanup_err(child.start_kill());
                    ignore_cleanup_err(child.try_wait());
                }
                return;
            }
            kill_tree_sync_os(
                pid,
                #[cfg(windows)]
                &mut self.job,
            );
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
#[path = "tests/process.rs"]
mod tests;
