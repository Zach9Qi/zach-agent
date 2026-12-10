#![cfg(test)]

use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;

use super::{
    GIT_BASH_COMMAND_ENV, GIT_BASH_LAUNCH_SCRIPT, MAX_COMMAND_UTF16_UNITS, ProcessTreeGuard,
    check_command_length, prepare_shell_env, shell_launch_args,
};
use crate::shell::{ResolvedShell, ShellKind};

#[derive(Debug, Clone, PartialEq, Eq)]
enum MockKillEvent {
    SyncTree { pid: u32, alive_before_kill: bool },
    AsyncTree { pid: u32, alive_before_kill: bool },
}

#[derive(Debug, Clone, Default)]
pub(super) struct KillTestHook {
    events: Arc<Mutex<Vec<MockKillEvent>>>,
}

impl KillTestHook {
    fn events(&self) -> Vec<MockKillEvent> {
        self.events.lock().expect("events lock").clone()
    }

    pub(super) fn kill_tree_sync(&self, pid: u32) {
        let alive_before_kill = test_pid_is_alive(pid);
        self.events
            .lock()
            .expect("events lock")
            .push(MockKillEvent::SyncTree {
                pid,
                alive_before_kill,
            });
    }

    pub(super) async fn kill_tree_async(&self, pid: u32, child: &mut tokio::process::Child) {
        let alive_before_kill = matches!(child.try_wait(), Ok(None));
        self.events
            .lock()
            .expect("events lock")
            .push(MockKillEvent::AsyncTree {
                pid,
                alive_before_kill,
            });
        let _ = child.start_kill();
        let _ = child.wait().await;
    }
}

impl ProcessTreeGuard {
    fn with_test_hook(child: tokio::process::Child, hook: KillTestHook) -> Self {
        let pid = child.id();
        Self {
            pid,
            child: Some(child),
            armed: true,
            #[cfg(windows)]
            job: None,
            test_hook: Some(hook),
        }
    }

    const fn is_armed(&self) -> bool {
        self.armed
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
    let hook = KillTestHook::default();
    let child = spawn_fast_child();
    let mut guard = ProcessTreeGuard::with_test_hook(child, hook.clone());
    assert!(guard.is_armed());

    let status = guard.wait_normal().await.expect("等待正常退出失败");
    assert!(status.success());
    assert!(!guard.is_armed(), "正常回收后必须立即解除武装");

    drop(guard);
    assert!(
        hook.events().is_empty(),
        "正常退出并 disarm 后 Drop 绝不能调用进程树清理"
    );
}

#[tokio::test]
async fn dropping_armed_guard_invokes_sync_tree_kill_before_killing_parent() {
    let hook = KillTestHook::default();
    let child = spawn_sleeping_child();
    let pid = child.id().expect("子进程应存在 PID");
    let guard = ProcessTreeGuard::with_test_hook(child, hook.clone());
    assert!(guard.is_armed());

    drop(guard);
    assert_eq!(
        hook.events(),
        vec![MockKillEvent::SyncTree {
            pid,
            alive_before_kill: true,
        }],
        "Drop 必须先执行整棵进程树清理，此时父进程尚未被 start_kill/wait 终止"
    );
}

#[tokio::test]
async fn async_termination_kills_once_before_parent_wait_and_disarms_before_drop() {
    let hook = KillTestHook::default();
    let child = spawn_sleeping_child();
    let pid = child.id().expect("子进程应存在 PID");
    let mut guard = ProcessTreeGuard::with_test_hook(child, hook.clone());

    guard.terminate_async().await;
    assert!(!guard.is_armed(), "异步清理完成后必须解除武装");

    drop(guard);
    assert_eq!(
        hook.events(),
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
    assert!(check_command_length(&"\u{1F600}".repeat(MAX_COMMAND_UTF16_UNITS / 2 + 1)).is_err());
}
