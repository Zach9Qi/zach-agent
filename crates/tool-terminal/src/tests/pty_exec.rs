#![cfg(test)]

use std::fs;
use std::path::Path;

use serde_json::json;
use tempfile::TempDir;
use terminal_pty::{
    CommandState, CwdTrust, DEFAULT_READ_LINES, MAX_READ_LINES, ShellKind, TerminalRole,
    TerminalSessionMeta,
};
use workspace_sandbox::{WorkspacePathValidator, paths_equivalent};

use super::{
    AnsiTextStripper, resolve_chdir_for_reused_pty, verify_explicit_target_meta,
    wrap_command_with_chdir,
};
use crate::approved_cwd::ApprovedOmittedCwd;
use crate::aux_tools::parse_read_args;
use crate::config::{OutsidePolicy, TerminalConfig};
use crate::shell::test_shell;

#[test]
fn ansi_stripper_handles_chunk_split_csi_and_osc_sequences() {
    let mut stripper = AnsiTextStripper::default();
    let chunks = [
        "hello \x1b",
        "[38;5;42mwor",
        "ld\x1b[0m\r\nline2 \x1b]633;P;Cwd=/tmp",
        "\x07done\x1b]0;title\x1b",
        "\\!\n",
    ];
    let merged: String = chunks.iter().map(|c| stripper.push(c)).collect();
    assert_eq!(merged, "hello world\nline2 done!\n");
    assert!(!merged.contains('\x1b'));
    assert!(!merged.contains('\r'));
}

#[test]
fn wrap_command_with_chdir_escapes_quotes_and_preserves_shell_scope() {
    let ps = wrap_command_with_chdir(
        ShellKind::Pwsh,
        Path::new(r"C:\work\o'reilly dir"),
        "Get-Location",
    );
    assert_eq!(
        ps,
        "Set-Location -LiteralPath 'C:\\work\\o''reilly dir' -ErrorAction Stop\nGet-Location"
    );

    let git_bash = wrap_command_with_chdir(
        ShellKind::GitBash,
        Path::new(r"C:\work\o'reilly dir"),
        "pwd; ls",
    );
    assert_eq!(
        git_bash,
        "if cd -- 'C:/work/o'\\''reilly dir'; then\npwd; ls\nelse\nfalse\nfi"
    );

    let posix = wrap_command_with_chdir(ShellKind::Bash, Path::new("/tmp/a'b c"), "pwd");
    assert_eq!(
        posix,
        "if cd -- '/tmp/a'\\''b c'; then\npwd\nelse\nfalse\nfi"
    );
}

#[test]
fn verify_explicit_target_meta_rejects_shell_kind_mismatch() {
    let meta = TerminalSessionMeta {
        terminal_id: "term_1".into(),
        session_id: Some("sess_1".into()),
        role: TerminalRole::Agent,
        shell_kind: ShellKind::GitBash,
        cwd: Path::new("/ws").to_path_buf(),
        cwd_trust: CwdTrust::Verified,
        cols: 100,
        rows: 30,
        command_state: CommandState::Idle,
        alternate_screen: false,
        awaiting_input: false,
    };
    let err = verify_explicit_target_meta(&meta, "sess_1", ShellKind::Pwsh)
        .expect_err("不同 ShellKind 的终端必须拒绝复用以守住 ADR-0022 语法一致审批边界");
    assert!(err.contains("Git Bash") && err.contains("PowerShell 7"));
    assert!(verify_explicit_target_meta(&meta, "sess_1", ShellKind::GitBash).is_ok());
}

#[test]
fn parse_read_args_validates_bounds_and_clamps_max_lines() {
    assert_eq!(
        parse_read_args(&json!({ "terminal_id": "term_1" })).unwrap(),
        ("term_1".to_owned(), DEFAULT_READ_LINES)
    );
    assert_eq!(
        parse_read_args(&json!({ "terminal_id": "term_1", "lines": 9999 })).unwrap(),
        ("term_1".to_owned(), MAX_READ_LINES)
    );
    for bad in [
        json!({}),
        json!({ "terminal_id": "   " }),
        json!({ "terminal_id": "term 1" }),
        json!({ "terminal_id": "term_1", "lines": 0 }),
        json!({ "terminal_id": "term_1", "lines": -5 }),
        json!({ "terminal_id": "term_1", "lines": 1.5 }),
        json!({ "terminal_id": "term_1", "lines": "80" }),
    ] {
        assert!(parse_read_args(&bad).is_err(), "非法入参必须拒绝：{bad}");
    }
}

#[test]
fn resolve_chdir_for_reused_pty_resets_untrusted_cwd_to_workspace_root() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let ws = temp.path().join("ws");
    let outside = temp.path().join("outside");
    fs::create_dir_all(&ws).unwrap();
    fs::create_dir_all(&outside).unwrap();

    let cfg = TerminalConfig::new(&ws, test_shell())
        .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate);
    let validator = WorkspacePathValidator::new(&ws, Vec::new()).unwrap();
    let meta = TerminalSessionMeta {
        terminal_id: "term_1".into(),
        session_id: Some("sess_1".into()),
        role: TerminalRole::Agent,
        shell_kind: cfg.shell.kind,
        cwd: outside,
        cwd_trust: CwdTrust::Untrusted,
        cols: 100,
        rows: 30,
        command_state: CommandState::Idle,
        alternate_screen: true,
        awaiting_input: false,
    };

    let chdir = resolve_chdir_for_reused_pty(&validator, &cfg, &meta, None, None, true)
        .expect("Untrusted cwd 省略参数时应安全重置为工作区根")
        .expect("Untrusted cwd 必须生成切回工作区根的 chdir");
    assert!(
        paths_equivalent(&chdir, validator.workspace_root()),
        "期望重置回工作区根 {}，实际 {}",
        validator.workspace_root().display(),
        chdir.display()
    );
}

#[test]
fn resolve_chdir_for_reused_pty_enforces_approved_grant_for_outside_cwd() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let ws = temp.path().join("ws");
    let sub = ws.join("sub");
    let outside_a = temp.path().join("outside_a");
    let outside_b = temp.path().join("outside_b");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(&outside_a).unwrap();
    fs::create_dir_all(&outside_b).unwrap();

    let cfg = TerminalConfig::new(&ws, test_shell())
        .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate);
    let validator = WorkspacePathValidator::new(&ws, Vec::new()).unwrap();

    let mut meta = TerminalSessionMeta {
        terminal_id: "term_1".into(),
        session_id: Some("sess_1".into()),
        role: TerminalRole::Agent,
        shell_kind: cfg.shell.kind,
        cwd: outside_a.clone(),
        cwd_trust: CwdTrust::Verified,
        cols: 100,
        rows: 30,
        command_state: CommandState::Idle,
        alternate_screen: false,
        awaiting_input: false,
    };

    // 未核准凭证、terminal_id 不匹配、目录漂移均必须拦截
    assert!(
        resolve_chdir_for_reused_pty(&validator, &cfg, &meta, None, None, true)
            .expect_err("无核准凭证不得复用工作区外 PTY")
            .contains("未经本次审批核准")
    );
    let wrong_tid = ApprovedOmittedCwd::new("term_2", outside_a.clone());
    assert!(
        resolve_chdir_for_reused_pty(&validator, &cfg, &meta, None, Some(&wrong_tid), true)
            .is_err()
    );
    let wrong_dir = ApprovedOmittedCwd::new("term_1", outside_b);
    assert!(
        resolve_chdir_for_reused_pty(&validator, &cfg, &meta, None, Some(&wrong_dir), true)
            .is_err()
    );

    // 精确匹配 (terminal_id, canonical_cwd) 时放行
    let matched = ApprovedOmittedCwd::new("term_1", outside_a);
    assert_eq!(
        resolve_chdir_for_reused_pty(&validator, &cfg, &meta, None, Some(&matched), true).unwrap(),
        None
    );

    // 工作区内子目录无需区外凭证
    meta.cwd = sub;
    assert_eq!(
        resolve_chdir_for_reused_pty(&validator, &cfg, &meta, None, None, true).unwrap(),
        None
    );
}
