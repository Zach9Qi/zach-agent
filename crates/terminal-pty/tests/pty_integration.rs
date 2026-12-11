//! `terminal-pty` 真实 PTY 集成测试（T-088 A3）：
//! - Windows 实测 PowerShell 5.1、`pwsh` 与 Git Bash 下的环境隔离、持久 `cwd` 同步、脱敏、抗伪造 `633;D` 与零孤儿进程树清理；
//! - 全平台实测并发 `seq` 原子快照、多会话隔离、`Agent` 4 终端上限、`User` 角色保留与解绑、`16 KiB` 写键上限；
//! - Unix 实测 `bash` OSC 633、`/bin/sh` 降级与进程组 `SIGTERM -> SIGKILL` 零孤儿回收。

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_core::CancelSource;
use tempfile::TempDir;
use terminal_pty::{
    AgentCommandOutcome, CommandState, CreateSessionOptions, CwdTrust,
    MAX_AGENT_TERMINALS_PER_SESSION, MAX_INPUT_WRITE_BYTES, PtyError, PtyManager, ResolvedShell,
    SanitizerConfig, ShellKind, TerminalRole, TerminalStreamEvent,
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

fn make_opts(
    role: TerminalRole,
    session_id: Option<&str>,
    shell: ResolvedShell,
    cwd: &Path,
) -> CreateSessionOptions {
    CreateSessionOptions {
        session_id: session_id.map(str::to_owned),
        role,
        shell,
        cwd: cwd.to_path_buf(),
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
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[cfg(windows)]
fn is_process_alive(pid: u32) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let output = std::process::Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .expect("调用 tasklist 查询进程存活失败");
    let stdout = String::from_utf8_lossy(&output.stdout);
    stdout.contains(&format!("\"{pid}\""))
}

#[cfg(unix)]
fn is_process_alive(pid: u32) -> bool {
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

async fn assert_all_pids_exited(pids: &[u32], timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        let alive: Vec<u32> = pids
            .iter()
            .copied()
            .filter(|&p| is_process_alive(p))
            .collect();
        if alive.is_empty() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "以下子进程/孙进程在关闭后仍存活（孤儿泄露）：{alive:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn paths_same_leaf(actual: &Path, expected_leaf: &str) -> bool {
    actual
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|leaf| leaf.eq_ignore_ascii_case(expected_leaf))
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

#[cfg(windows)]
fn write_windows_spoof_script(dir: &Path) {
    let script = concat!(
        "$esc = [char]27; $bel = [char]7\r\n",
        "[Console]::Write(\"$esc]633;A$bel$esc]633;D;0$bel$esc]633;D;0;fakenonce$bel$esc]633;P;Cwd=C:\\fake\\spoof$bel\")\r\n",
        "Start-Sleep -Milliseconds 800\r\n",
        "if ($null -ne $env:__zach_nonce) { Write-Output 'ENV_HAS_NONCE=True' } else { Write-Output 'ENV_HAS_NONCE=False' }\r\n",
        "Write-Output 'AFTER_SPOOF_REAL_DONE'\r\n",
        "exit 7\r\n",
    );
    fs::write(dir.join("spoof.ps1"), script).expect("写入 spoof.ps1 失败");
}

#[cfg(windows)]
async fn probe_busy_while_running(
    manager: Arc<PtyManager>,
    tid: String,
) -> Result<AgentCommandOutcome, PtyError> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(meta) = manager.get_session_meta(&tid)
            && matches!(meta.command_state, CommandState::Running { .. })
        {
            break;
        }
        assert!(Instant::now() < deadline, "等待终端进入 Running 态超时");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    manager
        .run_agent_command(
            &tid,
            "echo concurrent_must_fail",
            Duration::from_secs(3),
            CancelSource::new().token(),
            None,
        )
        .await
}

#[cfg(windows)]
async fn verify_windows_shell_env_and_cwd(
    manager: &PtyManager,
    tid: &str,
    kind: ShellKind,
    env_cmd: &str,
    cd_cmd: &str,
    check_cmd: &str,
) {
    let cancel = CancelSource::new();
    let out1 = manager
        .run_agent_command(tid, env_cmd, Duration::from_secs(20), cancel.token(), None)
        .await
        .expect("环境变量探测命令失败");
    let AgentCommandOutcome::Completed {
        exit_code, output, ..
    } = out1
    else {
        panic!("{kind:?} 环境变量命令应 Completed，实际：{out1:?}");
    };
    assert_eq!(exit_code, 0, "{kind:?} env 输出：{output:?}");
    assert!(
        output.contains("KEY=|TERM=xterm-256color|CT=truecolor|PAGER=cat|GIT=0|NC=|CI="),
        "{kind:?} 环境变量未按角色规则脱敏/注入：{output:?}"
    );

    let out2 = manager
        .run_agent_command(tid, cd_cmd, Duration::from_secs(15), cancel.token(), None)
        .await
        .expect("cd 命令失败");
    let AgentCommandOutcome::Completed {
        exit_code,
        output,
        cwd,
        cwd_trust,
    } = out2
    else {
        panic!("{kind:?} cd 命令应 Completed，实际：{out2:?}");
    };
    assert_eq!(exit_code, 0, "{kind:?}：{output:?}");
    assert!(
        output.contains("MOVED_中文"),
        "{kind:?} 中文输出缺失：{output:?}"
    );
    assert_eq!(cwd_trust, CwdTrust::Verified, "{kind:?} cwd 应可信");
    assert!(
        paths_same_leaf(&cwd, "sub_dir"),
        "{kind:?} OSC 633 cwd 应同步至 sub_dir，实际：{cwd:?}"
    );

    let out3 = manager
        .run_agent_command(
            tid,
            check_cmd,
            Duration::from_secs(15),
            cancel.token(),
            None,
        )
        .await
        .expect("进度与脱敏命令失败");
    let AgentCommandOutcome::Completed {
        exit_code, output, ..
    } = out3
    else {
        panic!("{kind:?} 进度命令应 Completed，实际：{out3:?}");
    };
    assert_eq!(exit_code, 0);
    assert!(
        output.contains("100% done"),
        "{kind:?} 进度终态缺失：{output:?}"
    );
    assert!(
        !output.contains("10%"),
        "{kind:?} 原地覆写未折叠：{output:?}"
    );
    assert!(
        output.contains("VAL=kept_42"),
        "{kind:?} 会话持久变量丢失：{output:?}"
    );
    assert!(
        !output.contains("sk-ant-api03-leaktest1234567890"),
        "{kind:?} 密钥未脱敏：{output:?}"
    );
    assert!(
        output.contains("[REDACTED]"),
        "{kind:?} 缺少脱敏占位符：{output:?}"
    );
    assert!(
        !output.contains("MOVED_中文"),
        "{kind:?} 不得混入上一条命令输出：{output:?}"
    );
}

#[cfg(windows)]
async fn verify_windows_shell_env_cwd_redaction_and_anti_spoof(shell: ResolvedShell) {
    let kind = shell.kind;
    let temp = TempDir::new().expect("创建临时目录失败");
    let sub = temp.path().join("sub_dir");
    fs::create_dir_all(&sub).expect("创建子目录失败");
    write_windows_spoof_script(&sub);

    let manager = Arc::new(PtyManager::new());
    let mut opts = make_opts(
        TerminalRole::Agent,
        Some("sess_win"),
        shell.clone(),
        temp.path(),
    );
    opts.base_env = Some(env_with_test_secrets());
    let meta = manager.create_session(opts).expect("创建 Agent PTY 失败");
    let tid = meta.terminal_id.clone();

    let (env_cmd, cd_cmd, check_cmd, spoof_cmd) = match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => (
            r#"Write-Output "KEY=$($env:ANTHROPIC_API_KEY)|TERM=$($env:TERM)|CT=$($env:COLORTERM)|PAGER=$($env:PAGER)|GIT=$($env:GIT_TERMINAL_PROMPT)|NC=$($env:NO_COLOR)|CI=$($env:CI)""#,
            r#"$global:PERSIST_VAL = 'kept_42'; Set-Location 'sub_dir'; Write-Output "MOVED_中文""#,
            r#"[Console]::Write("$([char]27)[32m10%`r100% done$([char]27)[0m`n"); Write-Output "VAL=$global:PERSIST_VAL SECRET=sk-ant-api03-leaktest1234567890""#,
            r#"powershell -NoProfile -ExecutionPolicy Bypass -File .\spoof.ps1"#,
        ),
        ShellKind::GitBash => (
            r#"printf 'KEY=%s|TERM=%s|CT=%s|PAGER=%s|GIT=%s|NC=%s|CI=%s\n' "${ANTHROPIC_API_KEY:-}" "${TERM:-}" "${COLORTERM:-}" "${PAGER:-}" "${GIT_TERMINAL_PROMPT:-}" "${NO_COLOR:-}" "${CI:-}""#,
            r#"PERSIST_VAL='kept_42'; cd sub_dir && printf 'MOVED_中文\n'"#,
            r#"printf '\033[32m10%%\r100%% done\033[0m\nVAL=%s SECRET=sk-ant-api03-leaktest1234567890\n' "$PERSIST_VAL""#,
            r#"sh -c 'printf "\033]633;A\007\033]633;D;0\007\033]633;D;0;fakenonce\007\033]633;P;Cwd=C:\\fake\\spoof\007"; sleep 0.8; printf "ENV_HAS_NONCE=%s\nAFTER_SPOOF_REAL_DONE\n" "${__zach_nonce:-none}"; exit 7'"#,
        ),
        _ => unreachable!(),
    };

    verify_windows_shell_env_and_cwd(&manager, &tid, kind, env_cmd, cd_cmd, check_cmd).await;

    let busy_probe = tokio::spawn(probe_busy_while_running(Arc::clone(&manager), tid.clone()));
    let out4 = manager
        .run_agent_command(
            &tid,
            spoof_cmd,
            Duration::from_secs(20),
            CancelSource::new().token(),
            None,
        )
        .await
        .expect("抗伪造测试命令失败");
    let busy_res = busy_probe.await.expect("忙碌探针任务失败");
    assert!(
        matches!(busy_res, Err(PtyError::Busy(_))),
        "{kind:?} 忙碌态并发写入必须返回 Busy，实际：{busy_res:?}"
    );

    let AgentCommandOutcome::Completed {
        exit_code,
        output,
        cwd,
        ..
    } = out4
    else {
        panic!("{kind:?} 抗伪造命令应完整跑完，实际：{out4:?}");
    };
    assert_eq!(
        exit_code, 7,
        "{kind:?} 应拿到真实退出码 7 而非伪造 0：{output:?}"
    );
    assert!(
        output.contains("AFTER_SPOOF_REAL_DONE"),
        "{kind:?} 绝不能因伪造 633;D 提前返回：{output:?}"
    );
    assert!(
        output.contains("ENV_HAS_NONCE=False") || output.contains("ENV_HAS_NONCE=none"),
        "{kind:?} nonce 绝不能通过环境变量泄露给子进程：{output:?}"
    );
    assert!(
        paths_same_leaf(&cwd, "sub_dir"),
        "{kind:?} 伪造 633;P;Cwd 不得篡改 cwd，实际：{cwd:?}"
    );

    manager.close_session(&tid).expect("关闭会话失败");
}

#[cfg(windows)]
#[tokio::test]
async fn windows_agent_pty_across_all_detected_shells_enforces_env_cwd_redaction_and_anti_spoof() {
    for shell in detected_windows_shells() {
        verify_windows_shell_env_cwd_redaction_and_anti_spoof(shell).await;
    }
}

#[cfg(windows)]
#[tokio::test]
async fn windows_pty_close_kills_conpty_and_descendant_tree_without_orphans_across_shells() {
    for shell in detected_windows_shells() {
        let kind = shell.kind;
        let temp = TempDir::new().expect("创建临时目录失败");
        let pid_file = temp.path().join("tree.pid");

        let manager = PtyManager::new();
        let meta = manager
            .create_session(make_opts(
                TerminalRole::Agent,
                Some("sess_tree"),
                shell.clone(),
                temp.path(),
            ))
            .expect("创建 PTY 失败");
        let tid = meta.terminal_id.clone();

        let spawn_cmd = match kind {
            ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
                r#"$p = Start-Process -FilePath 'ping.exe' -ArgumentList '-n','30','127.0.0.1' -WindowStyle Hidden -PassThru; [System.IO.File]::WriteAllText('tree.pid.tmp', ($PID.ToString() + [Environment]::NewLine + $p.Id.ToString())); [System.IO.File]::Move('tree.pid.tmp', 'tree.pid'); Wait-Process -Id $p.Id"#
            }
            ShellKind::GitBash => {
                r#"sleep 30 & gpid=$!; printf '%s\n%s\n' "$(cat /proc/$$/winpid)" "$(cat /proc/$gpid/winpid)" > tree.pid.tmp && mv tree.pid.tmp tree.pid; wait"#
            }
            _ => unreachable!(),
        };

        // 短超时验证保活（进程仍 Running），再 close_session 验证无 ConPTY 死锁且零孤儿残留。
        let outcome = manager
            .run_agent_command(
                &tid,
                spawn_cmd,
                Duration::from_secs(4),
                CancelSource::new().token(),
                None,
            )
            .await
            .expect("运行后台进程命令失败");
        assert!(
            matches!(outcome, AgentCommandOutcome::TimedOut { .. }),
            "{kind:?} 应超时保活，实际：{outcome:?}"
        );
        assert!(
            matches!(
                manager.get_session_meta(&tid).expect("meta").command_state,
                CommandState::Running { .. }
            ),
            "{kind:?} 超时保活后应仍为 Running"
        );

        let pids = wait_for_pids_file(&pid_file, 2, Duration::from_secs(5)).await;
        let close_start = Instant::now();
        manager.close_session(&tid).expect("关闭会话失败");
        assert!(
            close_start.elapsed() < Duration::from_secs(10),
            "{kind:?} close_session 不得发生 ConPTY 关柄死锁"
        );
        assert_all_pids_exited(&pids, Duration::from_secs(5)).await;
    }
}

#[tokio::test]
async fn pty_atomic_seq_snapshot_and_concurrent_attach_have_monotonic_seq_without_duplicates() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = default_test_shell();
    let kind = shell.kind;
    let manager = Arc::new(PtyManager::new());
    let meta = manager
        .create_session(make_opts(
            TerminalRole::Agent,
            Some("sess_seq"),
            shell,
            temp.path(),
        ))
        .expect("创建 PTY 失败");
    let tid = meta.terminal_id.clone();

    let burst_cmd = match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            r#"1..40 | ForEach-Object { Write-Output "SEQ_LINE_$_"; Start-Sleep -Milliseconds 15 }"#
        }
        _ => {
            r#"i=1; while [ $i -le 40 ]; do printf 'SEQ_LINE_%s\n' "$i"; i=$((i+1)); sleep 0.015; done"#
        }
    };

    let mgr_run = Arc::clone(&manager);
    let tid_run = tid.clone();
    let runner = tokio::spawn(async move {
        mgr_run
            .run_agent_command(
                &tid_run,
                burst_cmd,
                Duration::from_secs(20),
                CancelSource::new().token(),
                None,
            )
            .await
    });

    tokio::time::sleep(Duration::from_millis(250)).await;
    let (snapshot, mut rx) = manager.attach(&tid).expect("并发 attach 失败");
    let mut last_seq = snapshot.seq;
    let mut received_events = 0usize;

    let collect_deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < collect_deadline {
        match tokio::time::timeout(Duration::from_millis(300), rx.recv()).await {
            Ok(Some(TerminalStreamEvent::Data { seq, .. })) => {
                assert!(
                    seq > last_seq,
                    "增量事件 seq({seq}) 必须严格大于前序/快照 seq({last_seq})"
                );
                last_seq = seq;
                received_events += 1;
            }
            Ok(Some(TerminalStreamEvent::Exited { seq, .. })) => {
                assert!(seq > last_seq);
                break;
            }
            Ok(None) | Err(_) => {
                if runner.is_finished() {
                    break;
                }
            }
        }
    }

    let _ = runner.await.expect("命令任务 join 失败");
    assert!(
        received_events > 0,
        "高频输出期间并发 attach 应收到严格递增增量事件"
    );
    assert!(
        !snapshot.replay_ansi.contains("\x1b]52;"),
        "replay_ansi 必须过白名单不含 OSC 52"
    );
    manager.shutdown_all();
}

#[tokio::test]
async fn pty_manager_enforces_user_role_isolation_agent_limit_and_lifecycle() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = default_test_shell();
    let manager = PtyManager::new();

    // Agent 缺少 session_id 必须拒绝
    let missing_sid = manager.create_session(make_opts(
        TerminalRole::Agent,
        None,
        shell.clone(),
        temp.path(),
    ));
    assert!(matches!(missing_sid, Err(PtyError::InvalidInput(_))));

    // 创建 1 个 User 终端（绑定 sess_a）与 1 个全局 User 终端
    let mut user_opts = make_opts(
        TerminalRole::User,
        Some("sess_a"),
        shell.clone(),
        temp.path(),
    );
    user_opts.base_env = Some(env_with_test_secrets());
    let user_a = manager
        .create_session(user_opts)
        .expect("创建 User 终端失败");
    let user_global = manager
        .create_session(make_opts(
            TerminalRole::User,
            None,
            shell.clone(),
            temp.path(),
        ))
        .expect("创建全局 User 终端失败");

    // 严禁向 User 终端派发 Agent 受控命令
    let role_err = manager
        .run_agent_command(
            &user_a.terminal_id,
            "echo nope",
            Duration::from_secs(2),
            CancelSource::new().token(),
            None,
        )
        .await;
    assert!(matches!(role_err, Err(PtyError::RoleMismatch(_))));

    // 单次 write_input 超过 16 KiB 拒绝
    let huge = vec![b'a'; MAX_INPUT_WRITE_BYTES + 1];
    assert!(matches!(
        manager.write_input(&user_a.terminal_id, &huge),
        Err(PtyError::InvalidInput(_))
    ));

    // 单会话 Agent 终端上限 4 个，第 5 个拒绝
    for _ in 0..MAX_AGENT_TERMINALS_PER_SESSION {
        manager
            .create_session(make_opts(
                TerminalRole::Agent,
                Some("sess_a"),
                shell.clone(),
                temp.path(),
            ))
            .expect("上限内创建 Agent 终端应成功");
    }
    let fifth = manager.create_session(make_opts(
        TerminalRole::Agent,
        Some("sess_a"),
        shell.clone(),
        temp.path(),
    ));
    assert!(matches!(fifth, Err(PtyError::LimitExceeded(_))));

    // 创建 sess_b 的 Agent 终端，验证 list_sessions 按会话严格隔离
    let agent_b = manager
        .create_session(make_opts(
            TerminalRole::Agent,
            Some("sess_b"),
            shell,
            temp.path(),
        ))
        .expect("sess_b 创建 Agent 终端应成功");

    let list_a = manager.list_sessions(Some("sess_a"));
    assert!(list_a.iter().any(|m| m.terminal_id == user_a.terminal_id));
    assert!(
        list_a
            .iter()
            .any(|m| m.terminal_id == user_global.terminal_id)
    );
    assert!(
        !list_a.iter().any(|m| m.terminal_id == agent_b.terminal_id),
        "sess_a 绝不能看到 sess_b 的终端"
    );

    // 模拟 delete_session：关闭 sess_a 的全部 Agent 终端并将绑定 sess_a 的 User 终端解绑为全局
    assert_eq!(
        manager.close_agent_sessions_for("sess_a"),
        MAX_AGENT_TERMINALS_PER_SESSION
    );
    assert_eq!(manager.unbind_user_sessions_for("sess_a"), 1);
    let user_a_after = manager
        .get_session_meta(&user_a.terminal_id)
        .expect("User 终端解绑后应继续存活");
    assert_eq!(user_a_after.session_id, None);

    manager.shutdown_all();
    assert!(manager.list_sessions(None).is_empty());
}

#[tokio::test]
async fn pty_user_terminal_preserves_env_and_agent_cancel_interrupts_cleanly() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = default_test_shell();
    let kind = shell.kind;
    let manager = Arc::new(PtyManager::new());

    // 1. User 终端保留 PAGER=less -R 与 GIT_TERMINAL_PROMPT=1，同时剔除敏感密钥
    let mut user_opts = make_opts(TerminalRole::User, None, shell.clone(), temp.path());
    user_opts.base_env = Some(env_with_test_secrets());
    let user = manager
        .create_session(user_opts)
        .expect("创建 User 终端失败");
    let user_probe = match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            "Write-Output \"USER_ENV=$($env:ANTHROPIC_API_KEY)|$($env:PAGER)|$($env:GIT_TERMINAL_PROMPT)\"\r"
        }
        _ => {
            "printf 'USER_ENV=%s|%s|%s\\n' \"${ANTHROPIC_API_KEY:-}\" \"${PAGER:-}\" \"${GIT_TERMINAL_PROMPT:-}\"\r"
        }
    };
    manager
        .write_input(&user.terminal_id, user_probe.as_bytes())
        .expect("向 User 终端写键失败");
    let deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let screen = manager
            .read_plain_text(&user.terminal_id, Some(40))
            .expect("读取 User 屏失败");
        if screen.contains("USER_ENV=|less -R|1") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "User 终端应保留原生 PAGER 与 GIT_TERMINAL_PROMPT 且剔除密钥，当前屏：{screen:?}"
        );
        tokio::time::sleep(Duration::from_millis(80)).await;
    }

    // 2. Agent 终端执行长命令进入 Running 后协作式取消（CancelToken）返回 Cancelled 并可干净关闭回收
    let agent = manager
        .create_session(make_opts(
            TerminalRole::Agent,
            Some("sess_cancel"),
            shell,
            temp.path(),
        ))
        .expect("创建 Agent 终端失败");
    let sleep_cmd = match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => "Start-Sleep -Seconds 30",
        _ => "sleep 30",
    };
    let cancel = CancelSource::new();
    let cancel_trigger = cancel.clone();
    let mgr_watch = Arc::clone(&manager);
    let tid_watch = agent.terminal_id.clone();
    tokio::spawn(async move {
        let wait_deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < wait_deadline {
            if let Ok(meta) = mgr_watch.get_session_meta(&tid_watch)
                && matches!(meta.command_state, CommandState::Running { .. })
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        tokio::time::sleep(Duration::from_millis(120)).await;
        cancel_trigger.cancel();
    });
    let outcome = manager
        .run_agent_command(
            &agent.terminal_id,
            sleep_cmd,
            Duration::from_secs(15),
            cancel.token(),
            None,
        )
        .await
        .expect("取消路径应返回 AgentCommandOutcome::Cancelled");
    assert!(
        matches!(outcome, AgentCommandOutcome::Cancelled { .. }),
        "触发 CancelToken 必须返回 Cancelled，实际：{outcome:?}"
    );
    manager.shutdown_all();
}

#[tokio::test]
async fn pty_early_cancel_during_dispatch_gate_recovers_cleanly() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = default_test_shell();
    let kind = shell.kind;
    let manager = PtyManager::new();
    let agent = manager
        .create_session(make_opts(
            TerminalRole::Agent,
            Some("sess_early_cancel"),
            shell,
            temp.path(),
        ))
        .expect("创建 Agent 终端失败");
    let sleep_cmd = match kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => "Start-Sleep -Seconds 30",
        _ => "sleep 30",
    };

    // 先跑一条暖机命令确保 prompt_ready，再立即派发并在 dispatch_gate_active 窗口取消
    let warm = manager
        .run_agent_command(
            &agent.terminal_id,
            "echo warm_ok",
            Duration::from_secs(15),
            CancelSource::new().token(),
            None,
        )
        .await
        .expect("暖机命令失败");
    assert!(matches!(
        warm,
        AgentCommandOutcome::Completed { exit_code: 0, .. }
    ));

    let early_cancel = CancelSource::new();
    let early_trigger = early_cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(2)).await;
        early_trigger.cancel();
    });
    let early_out = manager
        .run_agent_command(
            &agent.terminal_id,
            sleep_cmd,
            Duration::from_secs(10),
            early_cancel.token(),
            None,
        )
        .await
        .expect("早期取消不应抛错");
    assert!(matches!(
        early_out,
        AgentCommandOutcome::Cancelled { .. } | AgentCommandOutcome::Completed { .. }
    ));

    let idle_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if matches!(
            manager
                .get_session_meta(&agent.terminal_id)
                .expect("meta")
                .command_state,
            CommandState::Idle
        ) {
            break;
        }
        assert!(
            Instant::now() < idle_deadline,
            "早期取消后会话不得永久锁死在 Running"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let recovered = manager
        .run_agent_command(
            &agent.terminal_id,
            "echo recovered_after_cancel",
            Duration::from_secs(15),
            CancelSource::new().token(),
            None,
        )
        .await
        .expect("恢复 Idle 后应可执行下一条命令");
    let AgentCommandOutcome::Completed {
        exit_code, output, ..
    } = recovered
    else {
        panic!("恢复后命令应 Completed，实际：{recovered:?}");
    };
    assert_eq!(exit_code, 0);
    assert!(output.contains("recovered_after_cancel"), "{output:?}");

    manager.shutdown_all();
}

#[test]
fn pty_manager_concurrent_create_session_never_exceeds_agent_limit() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = default_test_shell();
    let manager = Arc::new(PtyManager::new());

    let mut handles = Vec::new();
    for _ in 0..8 {
        let mgr = Arc::clone(&manager);
        let sh = shell.clone();
        let cwd = temp.path().to_path_buf();
        handles.push(std::thread::spawn(move || {
            mgr.create_session(make_opts(TerminalRole::Agent, Some("sess_race"), sh, &cwd))
        }));
    }

    let mut ok_count = 0usize;
    let mut limit_err_count = 0usize;
    for h in handles {
        match h.join().expect("并发创建线程 panic") {
            Ok(_) => ok_count += 1,
            Err(PtyError::LimitExceeded(_)) => limit_err_count += 1,
            Err(other) => panic!("非预期错误：{other:?}"),
        }
    }

    assert_eq!(ok_count, MAX_AGENT_TERMINALS_PER_SESSION);
    assert_eq!(limit_err_count, 8 - MAX_AGENT_TERMINALS_PER_SESSION);
    assert_eq!(
        manager.list_sessions(Some("sess_race")).len(),
        MAX_AGENT_TERMINALS_PER_SESSION
    );
    manager.shutdown_all();
}

#[cfg(unix)]
#[tokio::test]
async fn unix_agent_pty_supports_bash_osc633_anti_spoof_sh_fallback_and_zero_orphan_cleanup() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let sub = temp.path().join("sub_unix");
    fs::create_dir_all(&sub).expect("创建子目录失败");

    let manager = PtyManager::new();

    // /bin/sh 不支持 OSC 633 钩子：内联单次 nonce 可正常产出输出与退出码，且 cwd_trust 恒为 Untrusted
    let sh_meta = manager
        .create_session(make_opts(
            TerminalRole::Agent,
            Some("sess_sh"),
            ResolvedShell::new(ShellKind::Sh, "/bin/sh"),
            temp.path(),
        ))
        .expect("创建 /bin/sh PTY 失败");
    assert_eq!(sh_meta.cwd_trust, CwdTrust::Untrusted);
    let sh_out = manager
        .run_agent_command(
            &sh_meta.terminal_id,
            "printf 'SH_FALLBACK_OK\\n'; (exit 5)",
            Duration::from_secs(10),
            CancelSource::new().token(),
            None,
        )
        .await
        .expect("/bin/sh 降级执行命令不应锁死");
    let AgentCommandOutcome::Completed {
        exit_code,
        output,
        cwd_trust,
        ..
    } = sh_out
    else {
        panic!("/bin/sh 命令应 Completed，实际：{sh_out:?}");
    };
    assert_eq!(exit_code, 5, "/bin/sh 应返回真实退出码 5：{output:?}");
    assert!(output.contains("SH_FALLBACK_OK"), "{output:?}");
    assert_eq!(cwd_trust, CwdTrust::Untrusted);
    manager
        .close_session(&sh_meta.terminal_id)
        .expect("关闭 sh 失败");

    // 探测 bash 跑完整 OSC 633 + 抗伪造 + 进程组零孤儿清理
    let res = resolve_host_shell(ShellPreference::Bash);
    let Some(bash_shell) = res
        .resolved
        .filter(|s| !res.selected_unavailable && s.kind == ShellKind::Bash)
    else {
        assert!(std::env::var_os("CI").is_none(), "Unix CI 必须存在 bash");
        return;
    };

    let mut opts = make_opts(
        TerminalRole::Agent,
        Some("sess_unix"),
        bash_shell,
        temp.path(),
    );
    opts.base_env = Some(env_with_test_secrets());
    let meta = manager.create_session(opts).expect("创建 bash PTY 失败");
    let tid = meta.terminal_id.clone();

    let out = manager
        .run_agent_command(
            &tid,
            r#"cd sub_unix && printf 'ENV=%s|%s|%s\n' "${ANTHROPIC_API_KEY:-}" "${PAGER:-}" "${GIT_TERMINAL_PROMPT:-}""#,
            Duration::from_secs(10),
            CancelSource::new().token(),
            None,
        )
        .await
        .expect("bash 命令失败");
    let AgentCommandOutcome::Completed {
        exit_code,
        output,
        cwd,
        cwd_trust,
    } = out
    else {
        panic!("bash 命令应 Completed，实际：{out:?}");
    };
    assert_eq!(exit_code, 0);
    assert!(output.contains("ENV=|cat|0"), "{output:?}");
    assert_eq!(cwd_trust, CwdTrust::Verified);
    assert!(paths_same_leaf(&cwd, "sub_unix"));

    // 真实子进程伪造 633;D 与 633;P;Cwd
    let spoof = manager
        .run_agent_command(
            &tid,
            r#"sh -c 'printf "\033]633;A\007\033]633;D;0\007\033]633;D;0;badnonce\007\033]633;P;Cwd=/tmp/spoof\007"; sleep 0.4; printf "UNIX_REAL_DONE\n"; exit 9'"#,
            Duration::from_secs(10),
            CancelSource::new().token(),
            None,
        )
        .await
        .expect("抗伪造命令失败");
    let AgentCommandOutcome::Completed {
        exit_code,
        output,
        cwd,
        ..
    } = spoof
    else {
        panic!("抗伪造应完整完成，实际：{spoof:?}");
    };
    assert_eq!(exit_code, 9);
    assert!(output.contains("UNIX_REAL_DONE"));
    assert!(paths_same_leaf(&cwd, "sub_unix"));

    // 后台孙进程零孤儿回收
    let pid_file = sub.join("unix_tree.pid");
    let timeout_out = manager
        .run_agent_command(
            &tid,
            r#"sh -c 'sleep 30 & gpid=$!; printf "%s\n%s\n" "$$" "$gpid" > unix_tree.pid.tmp && mv unix_tree.pid.tmp unix_tree.pid; wait'"#,
            Duration::from_secs(2),
            CancelSource::new().token(),
            None,
        )
        .await
        .expect("启动孙进程命令失败");
    assert!(matches!(timeout_out, AgentCommandOutcome::TimedOut { .. }));
    let pids = wait_for_pids_file(&pid_file, 2, Duration::from_secs(4)).await;
    manager.close_session(&tid).expect("关闭 bash PTY 失败");
    assert_all_pids_exited(&pids, Duration::from_secs(5)).await;
}
