//! 按 `ShellKind` 构造 shell 启动命令（ADR-0022 第 3 节）、进程树清理策略与 RAII `ProcessTreeGuard`。

use std::ffi::OsString;
use std::future::Future;
use std::io;
use std::path::Path;
use std::pin::Pin;
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use tokio::process::{Child, Command};

use crate::shell::{ResolvedShell, ShellKind};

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
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SystemTreeKiller;

#[cfg(unix)]
fn send_signal_process_group(pid: u32, signal: nix::sys::signal::Signal) {
    if let Ok(raw_pid) = i32::try_from(pid)
        && raw_pid > 0
    {
        let _ = nix::sys::signal::killpg(nix::unistd::Pid::from_raw(raw_pid), signal);
    }
}

#[cfg(windows)]
fn run_taskkill_sync(pid: u32) {
    use std::os::windows::process::CommandExt;

    let _ = std::process::Command::new("taskkill")
        .args(["/PID", &pid.to_string(), "/T", "/F"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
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
    let _ = tokio::time::timeout(Duration::from_secs(5), cmd.status()).await;
}

impl TreeKiller for SystemTreeKiller {
    fn kill_tree_sync(&self, pid: u32) {
        #[cfg(windows)]
        {
            run_taskkill_sync(pid);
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
                // Windows 严格先 taskkill /T /F 清理整棵进程树，再 start_kill 与 wait 回收父进程，
                // 防止父进程先退出导致孙进程脱离进程树追踪而逃逸。
                run_taskkill_async(pid).await;
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            }
            #[cfg(unix)]
            {
                // Unix 保持父进程未提前回收（防止 PID/PGID 被操作系统复用）：
                // 先向独立进程组发 SIGTERM 并等待 200ms 优雅退出窗口，随后无条件补发 SIGKILL
                // 彻底清除忽略 SIGTERM 的孙进程，最后再 start_kill 兜底并 wait 回收父进程。
                send_signal_process_group(pid, nix::sys::signal::Signal::SIGTERM);
                tokio::time::sleep(Duration::from_millis(200)).await;
                send_signal_process_group(pid, nix::sys::signal::Signal::SIGKILL);
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
            }
            #[cfg(not(any(unix, windows)))]
            {
                let _ = pid;
                let _ = child.start_kill();
                let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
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
        Self::with_killer(child, SystemTreeKiller)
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
            let _ = child.start_kill();
            let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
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
            let _ = child.start_kill();
            let _ = child.try_wait();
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

/// 按 shell 种类返回启动参数（不含可执行文件本身）：
/// PowerShell `-NoLogo -NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -OutputFormat Text -EncodedCommand <base64>`，
/// `/bin/sh` 为 `-c <command>`。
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
        ShellKind::Sh => vec!["-c".to_owned(), command.to_owned()],
    }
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

    std_cmd
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear()
        .envs(sanitized_env);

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
        MAX_COMMAND_UTF16_UNITS, ProcessTreeGuard, TreeKiller, check_command_length,
        shell_launch_args,
    };
    use crate::shell::ShellKind;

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
