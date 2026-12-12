//! `terminal-pty` 真实 PTY 集成测试（T-093 / T-101）：
//! - 全平台实测一次性 Agent 命令 PTY（`run_ephemeral_command`）：环境隔离、真实退出码、ANSI 色彩与 `\r` 折叠、
//!   双轨脱敏（纯文本 + 防绕过安全 SGR）以及正常退出/超时/取消/Future 直接 Drop/早期启动窗口全路径零孤儿进程树清理；
//! - 全平台实测全局人类交互终端（`PtyManager`）：原子 `seq` 快照、并发流式订阅、`16 KiB` 写键上限、
//!   保留用户原生 `PAGER`/`GIT_TERMINAL_PROMPT` 并剔除密钥，以及关闭无 ConPTY 死锁与零孤儿回收。

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_core::CancelSource;
use tempfile::TempDir;
use terminal_pty::{
    CreateSessionOptions, EphemeralCommandOptions, EphemeralCommandOutcome, MAX_INPUT_WRITE_BYTES,
    PtyError, PtyManager, ResolvedShell, SanitizerConfig, ShellKind, TerminalStreamEvent,
    run_ephemeral_command,
};
#[cfg(windows)]
use terminal_pty::{HostShellProbe, probe_git_bash, probe_pwsh, probe_windows_powershell};
#[cfg(not(windows))]
use terminal_pty::{ShellPreference, resolve_host_shell};

fn default_test_shell() -> ResolvedShell {
    #[cfg(windows)]
    {
        let path = probe_windows_powershell(&HostShellProbe)
            .expect("Windows 环境必须存在 Windows PowerShell 5.1");
        ResolvedShell::new(ShellKind::WindowsPowerShell, path)
    }
    #[cfg(not(windows))]
    {
        let bash = resolve_host_shell(ShellPreference::Bash);
        if let Some(shell) = bash.resolved
            && !bash.selected_unavailable
            && shell.kind == ShellKind::Bash
        {
            return shell;
        }
        ResolvedShell::new(ShellKind::Sh, "/bin/sh")
    }
}

fn make_user_opts(shell: ResolvedShell, cwd: &Path) -> CreateSessionOptions {
    CreateSessionOptions {
        shell,
        cwd: cwd.to_path_buf(),
        cols: Some(100),
        rows: Some(30),
        base_env: None,
        sanitizer: SanitizerConfig::default(),
    }
}

fn make_ephemeral_opts(
    shell: ResolvedShell,
    cwd: &Path,
    command: &str,
    timeout: Duration,
) -> EphemeralCommandOptions {
    EphemeralCommandOptions {
        shell,
        command: command.to_owned(),
        cwd: cwd.to_path_buf(),
        timeout,
        cols: Some(100),
        rows: Some(30),
        base_env: None,
        sanitizer: SanitizerConfig::default(),
    }
}

fn env_with_test_secrets() -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(k, _)| {
            let s = k.to_string_lossy();
            !s.eq_ignore_ascii_case("ANTHROPIC_API_KEY")
                && !s.eq_ignore_ascii_case("PAGER")
                && !s.eq_ignore_ascii_case("GIT_TERMINAL_PROMPT")
                && !s.eq_ignore_ascii_case("NO_COLOR")
                && !s.eq_ignore_ascii_case("CI")
        })
        .collect();
    env.push(("ANTHROPIC_API_KEY".into(), "sk-ant-env-secret-9999".into()));
    env.push(("PAGER".into(), "less -R".into()));
    env.push(("GIT_TERMINAL_PROMPT".into(), "1".into()));
    env.push(("NO_COLOR".into(), "1".into()));
    env.push(("CI".into(), "true".into()));
    env
}

fn make_descendant_spawn_cmd(kind: ShellKind, pid_file_name: &str) -> String {
    match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => format!(
            "$p = Start-Process -FilePath 'ping.exe' -ArgumentList '-n','30','127.0.0.1' -WindowStyle Hidden -PassThru; [System.IO.File]::WriteAllText('{pid_file_name}.tmp', ($PID.ToString() + [Environment]::NewLine + $p.Id.ToString())); [System.IO.File]::Move('{pid_file_name}.tmp', '{pid_file_name}'); Write-Output 'PARTIAL_BEFORE_KILL'; Wait-Process -Id $p.Id"
        ),
        ShellKind::GitBash => format!(
            "sleep 30 & gpid=$!; printf '%s\\n%s\\n' \"$(cat /proc/$$/winpid)\" \"$(cat /proc/$gpid/winpid)\" > '{pid_file_name}.tmp' && mv '{pid_file_name}.tmp' '{pid_file_name}'; printf 'PARTIAL_BEFORE_KILL\\n'; wait"
        ),
        _ => format!(
            "sleep 30 & gpid=$!; printf '%s\\n%s\\n' \"$$\" \"$gpid\" > '{pid_file_name}.tmp' && mv '{pid_file_name}.tmp' '{pid_file_name}'; printf 'PARTIAL_BEFORE_KILL\\n'; wait"
        ),
    }
}

async fn wait_for_pids_file(path: &Path, min_count: usize, timeout: Duration) -> Vec<u32> {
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
            "等待子进程写出 PID 文件 `{}` 超时",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

#[cfg(windows)]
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

#[cfg(windows)]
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

#[cfg(windows)]
fn alive_pids(pids: &[u32]) -> Vec<u32> {
    pids.iter()
        .copied()
        .filter(|&pid| is_pid_alive_windows(pid))
        .collect()
}

#[cfg(unix)]
fn alive_pids(pids: &[u32]) -> Vec<u32> {
    pids.iter()
        .copied()
        .filter(|&pid| {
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
        })
        .collect()
}

async fn assert_all_pids_exited(pids: &[u32], timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        let alive = alive_pids(pids);
        if alive.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "以下子进程/孙进程在清理后仍存活（孤儿泄露）：{alive:?}"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
}

#[cfg(windows)]
fn detected_windows_shells() -> Vec<ResolvedShell> {
    let mut shells = Vec::new();
    if let Some(ps51) = probe_windows_powershell(&HostShellProbe) {
        shells.push(ResolvedShell::new(ShellKind::WindowsPowerShell, ps51));
    }
    if let Some(pwsh) = probe_pwsh(&HostShellProbe) {
        shells.push(ResolvedShell::new(ShellKind::Pwsh, pwsh));
    }
    if let Some(git_bash) = probe_git_bash(&HostShellProbe) {
        shells.push(ResolvedShell::new(ShellKind::GitBash, git_bash));
    }
    assert!(!shells.is_empty(), "Windows 环境至少应探测到一种可用 shell");
    if std::env::var_os("CI").is_some() {
        assert_eq!(
            shells.len(),
            3,
            "Windows CI 必须同时覆盖 PowerShell 5.1、pwsh 与 Git Bash，实际：{shells:?}"
        );
    }
    shells
}

fn detected_platform_shells() -> Vec<ResolvedShell> {
    #[cfg(windows)]
    {
        detected_windows_shells()
    }
    #[cfg(not(windows))]
    {
        let mut shells = vec![ResolvedShell::new(ShellKind::Sh, "/bin/sh")];
        let bash = resolve_host_shell(ShellPreference::Bash);
        if let Some(shell) = bash.resolved
            && !bash.selected_unavailable
            && shell.kind == ShellKind::Bash
        {
            shells.push(shell);
        }
        shells
    }
}

#[tokio::test]
async fn ephemeral_command_across_shells_enforces_env_colors_redaction_and_exit_code() {
    let mut set = tokio::task::JoinSet::new();
    for shell in detected_platform_shells() {
        set.spawn(async move {
            let kind = shell.kind;
            let temp = TempDir::new().expect("创建临时目录失败");

            let (env_and_color_cmd, fail_cmd) = match kind {
                ShellKind::Pwsh | ShellKind::WindowsPowerShell => (
                    concat!(
                        r#"Write-Output "KEY=$($env:ANTHROPIC_API_KEY)|TERM=$($env:TERM)|CT=$($env:COLORTERM)|PAGER=$($env:PAGER)|GIT=$($env:GIT_TERMINAL_PROMPT)|NC=$($env:NO_COLOR)|CI=$($env:CI)";"#,
                        r#"[Console]::Write("$([char]27)[32m10%`r100% done 中文$([char]27)[0m`n");"#,
                        r#"[Console]::Write("SECRET=$([char]27)[31msk-$([char]27)[33mant-api03-leaktest1234567890$([char]27)[0m`n")"#,
                    ),
                    "Write-Output 'NONZERO_CHECK'; exit 7",
                ),
                _ => (
                    concat!(
                        r#"printf 'KEY=%s|TERM=%s|CT=%s|PAGER=%s|GIT=%s|NC=%s|CI=%s\n' "${ANTHROPIC_API_KEY:-}" "${TERM:-}" "${COLORTERM:-}" "${PAGER:-}" "${GIT_TERMINAL_PROMPT:-}" "${NO_COLOR:-}" "${CI:-}";"#,
                        r#"printf '\033[32m10%%\r100%% done 中文\033[0m\n';"#,
                        r#"printf 'SECRET=\033[31msk-\033[33mant-api03-leaktest1234567890\033[0m\n'"#,
                    ),
                    "printf 'NONZERO_CHECK\\n'; exit 7",
                ),
            };

            let mut env_opts = make_ephemeral_opts(
                shell.clone(),
                temp.path(),
                env_and_color_cmd,
                Duration::from_secs(20),
            );
            env_opts.base_env = Some(env_with_test_secrets());
            let fail_opts =
                make_ephemeral_opts(shell, temp.path(), fail_cmd, Duration::from_secs(15));

            let (env_res, fail_res) = tokio::join!(
                run_ephemeral_command(env_opts, CancelSource::new().token(), None),
                run_ephemeral_command(fail_opts, CancelSource::new().token(), None),
            );

            let outcome = env_res.expect("一次性 PTY 命令执行失败");
            let EphemeralCommandOutcome::Completed {
                exit_code,
                plain_output,
                display_ansi,
            } = outcome
            else {
                panic!("{kind:?} 应返回 Completed，实际：{outcome:?}");
            };

            assert_eq!(exit_code, 0, "{kind:?} plain={plain_output:?}");
            assert!(
                plain_output
                    .contains("KEY=|TERM=xterm-256color|CT=truecolor|PAGER=cat|GIT=0|NC=|CI="),
                "{kind:?} 环境变量未正确脱敏/注入：{plain_output:?}"
            );
            assert!(plain_output.contains("100% done 中文"), "{plain_output:?}");
            assert!(
                !plain_output.contains("10%"),
                "{kind:?} \\r 原地覆写应折叠：{plain_output:?}"
            );
            assert!(
                !plain_output.contains("\x1b["),
                "{kind:?} 发模型纯文本不得含 ANSI：{plain_output:?}"
            );
            assert!(
                !plain_output.contains("leaktest1234567890")
                    && !display_ansi.contains("leaktest1234567890"),
                "{kind:?} 密钥绝不可泄露：plain={plain_output:?} display={display_ansi:?}"
            );
            assert!(plain_output.contains("[REDACTED]"));
            assert!(
                display_ansi.contains("\x1b[0;32m100% done 中文\x1b[0m"),
                "{kind:?} 正常彩色行应保留安全 SGR：{display_ansi:?}"
            );

            let fail_outcome = fail_res.expect("非零退出码测试命令失败");
            assert!(
                matches!(
                    fail_outcome,
                    EphemeralCommandOutcome::Completed { exit_code: 7, .. }
                ),
                "{kind:?} 必须透传真实退出码 7，实际：{fail_outcome:?}"
            );
        });
    }
    while let Some(res) = set.join_next().await {
        res.expect("多 shell 并发验证任务不得 panic");
    }
}

#[tokio::test]
async fn ephemeral_command_timeout_kills_descendant_tree() {
    let shell = default_test_shell();
    let temp = TempDir::new().expect("创建临时目录失败");
    let timeout_cmd = make_descendant_spawn_cmd(shell.kind, "timeout.pid");
    #[cfg(windows)]
    let timeout_dur = Duration::from_millis(if std::env::var_os("CI").is_some() {
        2_500
    } else {
        1_800
    });
    #[cfg(not(windows))]
    let timeout_dur = Duration::from_millis(900);

    let timeout_out = run_ephemeral_command(
        make_ephemeral_opts(shell, temp.path(), &timeout_cmd, timeout_dur),
        CancelSource::new().token(),
        None,
    )
    .await
    .expect("超时测试命令不应返回 Err");
    assert!(
        matches!(timeout_out, EphemeralCommandOutcome::TimedOut { .. }),
        "应返回 TimedOut，实际：{timeout_out:?}"
    );
    let timeout_pids =
        wait_for_pids_file(&temp.path().join("timeout.pid"), 2, Duration::from_secs(2)).await;
    assert_all_pids_exited(&timeout_pids, Duration::from_secs(5)).await;
}

#[tokio::test]
async fn ephemeral_command_cancel_token_kills_descendant_tree() {
    let shell = default_test_shell();
    let temp = TempDir::new().expect("创建临时目录失败");
    let cancel_cmd = make_descendant_spawn_cmd(shell.kind, "cancel.pid");
    let cancel_file = temp.path().join("cancel.pid");
    let cancel = CancelSource::new();
    let trigger = cancel.clone();
    let cancel_file_watch = cancel_file.clone();
    tokio::spawn(async move {
        let _ = wait_for_pids_file(&cancel_file_watch, 2, Duration::from_secs(10)).await;
        trigger.cancel();
    });

    let cancel_out = run_ephemeral_command(
        make_ephemeral_opts(shell, temp.path(), &cancel_cmd, Duration::from_secs(20)),
        cancel.token(),
        None,
    )
    .await
    .expect("取消路径应返回 Ok(Cancelled)");
    assert!(
        matches!(cancel_out, EphemeralCommandOutcome::Cancelled { .. }),
        "应返回 Cancelled，实际：{cancel_out:?}"
    );
    let cancel_pids = wait_for_pids_file(&cancel_file, 2, Duration::from_secs(2)).await;
    assert_all_pids_exited(&cancel_pids, Duration::from_secs(5)).await;
}

#[tokio::test]
async fn ephemeral_command_future_drop_kills_descendant_tree() {
    let shell = default_test_shell();
    let temp = TempDir::new().expect("创建临时目录失败");
    let drop_cmd = make_descendant_spawn_cmd(shell.kind, "drop.pid");
    let drop_file = temp.path().join("drop.pid");
    let handle = tokio::spawn(run_ephemeral_command(
        make_ephemeral_opts(shell, temp.path(), &drop_cmd, Duration::from_secs(20)),
        CancelSource::new().token(),
        None,
    ));
    let drop_pids = wait_for_pids_file(&drop_file, 2, Duration::from_secs(10)).await;
    handle.abort();
    let _ = handle.await;
    assert_all_pids_exited(&drop_pids, Duration::from_secs(5)).await;
}

#[tokio::test]
async fn ephemeral_command_normal_exit_reaps_background_grandchild() {
    let shell = default_test_shell();
    let temp = TempDir::new().expect("创建临时目录失败");
    let normal_bg_cmd = match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            "$p = Start-Process -FilePath 'ping.exe' -ArgumentList '-n','30','127.0.0.1' -WindowStyle Hidden -PassThru; [System.IO.File]::WriteAllText('normal_bg.pid.tmp', $p.Id.ToString()); [System.IO.File]::Move('normal_bg.pid.tmp', 'normal_bg.pid'); Write-Output 'NORMAL_DONE'"
        }
        ShellKind::GitBash => {
            "sleep 30 & gpid=$!; printf '%s\\n' \"$(cat /proc/$gpid/winpid)\" > normal_bg.pid.tmp && mv normal_bg.pid.tmp normal_bg.pid; printf 'NORMAL_DONE\\n'"
        }
        _ => {
            "sleep 30 & gpid=$!; printf '%s\\n' \"$gpid\" > normal_bg.pid.tmp && mv normal_bg.pid.tmp normal_bg.pid; printf 'NORMAL_DONE\\n'"
        }
    };
    let normal_bg_out = run_ephemeral_command(
        make_ephemeral_opts(shell, temp.path(), normal_bg_cmd, Duration::from_secs(10)),
        CancelSource::new().token(),
        None,
    )
    .await
    .expect("正常退出含后台孙进程命令不应失败");
    assert!(
        matches!(
            normal_bg_out,
            EphemeralCommandOutcome::Completed { exit_code: 0, .. }
        ),
        "主命令退出后应清扫后台孙进程并返回 Completed(0)，实际：{normal_bg_out:?}"
    );
    let bg_pids = wait_for_pids_file(
        &temp.path().join("normal_bg.pid"),
        1,
        Duration::from_secs(2),
    )
    .await;
    assert_all_pids_exited(&bg_pids, Duration::from_secs(5)).await;
}

#[tokio::test]
async fn ephemeral_command_extra_detected_shells_clean_descendant_tree() {
    let default_kind = default_test_shell().kind;
    let extra_shells: Vec<ResolvedShell> = detected_platform_shells()
        .into_iter()
        .filter(|s| s.kind != default_kind)
        .collect();
    if extra_shells.is_empty() {
        return;
    }

    let mut set = tokio::task::JoinSet::new();
    for shell in extra_shells {
        set.spawn(async move {
            let temp = TempDir::new().expect("创建临时目录失败");
            let pid_file = temp.path().join("extra_cancel.pid");
            let cmd = make_descendant_spawn_cmd(shell.kind, "extra_cancel.pid");
            let cancel = CancelSource::new();
            let trigger = cancel.clone();
            let watch_file = pid_file.clone();
            tokio::spawn(async move {
                let _ = wait_for_pids_file(&watch_file, 2, Duration::from_secs(10)).await;
                trigger.cancel();
            });
            let out = run_ephemeral_command(
                make_ephemeral_opts(shell.clone(), temp.path(), &cmd, Duration::from_secs(20)),
                cancel.token(),
                None,
            )
            .await
            .expect("额外 shell 取消路径不应失败");
            assert!(
                matches!(out, EphemeralCommandOutcome::Cancelled { .. }),
                "{:?} 应返回 Cancelled，实际：{out:?}",
                shell.kind
            );
            let pids = wait_for_pids_file(&pid_file, 2, Duration::from_secs(2)).await;
            assert_all_pids_exited(&pids, Duration::from_secs(5)).await;
        });
    }
    while let Some(res) = set.join_next().await {
        res.expect("额外 shell 进程树回收任务不得 panic");
    }
}

#[tokio::test]
async fn ephemeral_command_early_abort_during_spawn_window_leaves_zero_orphan_processes() {
    let temp = Arc::new(TempDir::new().expect("创建临时目录失败"));
    let shell = default_test_shell();
    let kind = shell.kind;

    // 并发覆盖 spawn_blocking 启动前/启动中/刚派生出子进程等多个 1~25ms 早期中止窗口，
    // 验证前置 SpawnSlot + EphemeralPtyGuard 在任意时序被 abort/Drop 均零孤儿残留。
    let mut set = tokio::task::JoinSet::new();
    for (idx, delay_ms) in [1u64, 3, 8, 25].into_iter().enumerate() {
        let temp = Arc::clone(&temp);
        let shell = shell.clone();
        set.spawn(async move {
            let pid_name = format!("early_abort_{idx}.pid");
            let pid_file = temp.path().join(&pid_name);
            let cmd = match kind {
                ShellKind::Pwsh | ShellKind::WindowsPowerShell => format!(
                    "[System.IO.File]::WriteAllText('{pid_name}.tmp', $PID.ToString()); [System.IO.File]::Move('{pid_name}.tmp', '{pid_name}'); Start-Sleep -Seconds 30"
                ),
                ShellKind::GitBash => format!(
                    "printf '%s\\n' \"$(cat /proc/$$/winpid)\" > {pid_name}.tmp && mv {pid_name}.tmp {pid_name}; sleep 30"
                ),
                _ => format!(
                    "printf '%s\\n' \"$$\" > {pid_name}.tmp && mv {pid_name}.tmp {pid_name}; sleep 30"
                ),
            };

            let handle = tokio::spawn(run_ephemeral_command(
                make_ephemeral_opts(shell, temp.path(), &cmd, Duration::from_secs(20)),
                CancelSource::new().token(),
                None,
            ));
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            handle.abort();
            let _ = handle.await;

            // 给正在运行中的 spawn_blocking 留出完成启动检测与自毁的时间窗口，再复查 PID 文件。
            tokio::time::sleep(Duration::from_millis(400)).await;
            if let Ok(content) = std::fs::read_to_string(&pid_file) {
                let pids: Vec<u32> = content
                    .lines()
                    .filter_map(|line| line.trim().parse::<u32>().ok())
                    .collect();
                if !pids.is_empty() {
                    assert_all_pids_exited(&pids, Duration::from_secs(5)).await;
                }
            }
        });
    }
    while let Some(res) = set.join_next().await {
        res.expect("早期 abort 窗口并发任务不得 panic");
    }
}

#[tokio::test]
async fn user_pty_manager_supports_global_sessions_atomic_seq_snapshot_and_clean_close() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = default_test_shell();
    let kind = shell.kind;
    let manager = Arc::new(PtyManager::new());

    let mut opts1 = make_user_opts(shell.clone(), temp.path());
    opts1.base_env = Some(env_with_test_secrets());
    let u1 = manager.create_session(opts1).expect("创建终端 1 失败");
    let u2 = manager
        .create_session(make_user_opts(shell, temp.path()))
        .expect("创建终端 2 失败");

    // 全部人类终端全局可见且按序号排序
    let all = manager.list_sessions();
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].terminal_id, u1.terminal_id);
    assert_eq!(all[1].terminal_id, u2.terminal_id);

    // 单次 write_input 超过 16 KiB 拒绝
    let huge = vec![b'a'; MAX_INPUT_WRITE_BYTES + 1];
    assert!(matches!(
        manager.write_input(&u1.terminal_id, &huge),
        Err(PtyError::InvalidInput(_))
    ));

    // User 终端保留 PAGER=less -R 与 GIT_TERMINAL_PROMPT=1，同时剔除敏感密钥，且 attach 序列严格单调
    let (snapshot, mut rx) = manager.attach(&u1.terminal_id).expect("attach 失败");
    let mut last_seq = snapshot.seq;
    let probe = match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            "Write-Output \"USER_ENV=$($env:ANTHROPIC_API_KEY)|$($env:PAGER)|$($env:GIT_TERMINAL_PROMPT)\"\r"
        }
        _ => {
            "printf 'USER_ENV=%s|%s|%s\\n' \"${ANTHROPIC_API_KEY:-}\" \"${PAGER:-}\" \"${GIT_TERMINAL_PROMPT:-}\"\r"
        }
    };
    manager
        .write_input(&u1.terminal_id, probe.as_bytes())
        .expect("写键失败");

    let deadline = Instant::now() + Duration::from_secs(12);
    let mut saw_data_event = false;
    loop {
        while let Ok(ev) = rx.try_recv() {
            match ev {
                TerminalStreamEvent::Data { seq, .. } => {
                    assert!(seq > last_seq, "增量 seq 必须严格单调递增");
                    last_seq = seq;
                    saw_data_event = true;
                }
                TerminalStreamEvent::Exited { seq, .. } => {
                    assert!(seq > last_seq);
                }
            }
        }
        let screen = manager
            .read_plain_text(&u1.terminal_id, Some(40))
            .expect("读取人类终端屏幕失败");
        if screen.contains("USER_ENV=|less -R|1") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "User 终端应保留原生 PAGER 与 GIT_TERMINAL_PROMPT 且剔除密钥，当前屏：{screen:?}"
        );
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    assert!(saw_data_event, "交互输出期间必须收到单调递增 Data 事件");
    assert!(!snapshot.replay_ansi.contains("\x1b]52;"));

    let close_start = Instant::now();
    manager.shutdown_all();
    assert!(
        close_start.elapsed() < Duration::from_secs(10),
        "shutdown_all 不得发生 ConPTY 关柄死锁"
    );
    assert!(manager.list_sessions().is_empty());
}
