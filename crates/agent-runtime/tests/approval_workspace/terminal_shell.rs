use std::fs;
use std::sync::{Arc, RwLock};

use agent_core::{ApprovalMode, BeforeToolCall, RememberScope, Tool, ToolHookDecision};
use agent_runtime::{
    ApprovalDecisionDto, ChatStreamEvent, PersistentPolicyConfig, RuntimeTrustView,
    SaveSecurityPolicyInput, SendMessageInput, SetTerminalShellInput, TerminalShellPreferenceDto,
    WorkspaceRuntimeServices, build_tools_and_engine_with_runtime_services,
    build_workspace_tools_and_engine, normalize_trust_path_key,
};
use command_guard::ShellSyntax;
use serde_json::json;
use terminal_pty::{ResolvedShell, ShellKind};

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};
use crate::common::{MOCK_WIN_GIT_BIN_BASH, MockShellProbe};

#[cfg(windows)]
use super::support::make_configured_runtime;
use super::support::{make_runtime_with_shell_probe, resolve_approval, temp_dir};

#[test]
fn workspace_assembly_follows_turn_shell_snapshot() {
    let tmp = temp_dir("shell-assembly");
    let ws_dir = tmp.workspace("ws");
    let ws = fs::canonicalize(&ws_dir).expect("规范化工作区失败");
    let ws_str = workspace_sandbox::strip_display_path(&ws)
        .to_string_lossy()
        .into_owned();
    let terminal_of = |tools: &[Arc<dyn Tool>]| {
        tools
            .iter()
            .find(|tool| tool.definition().name == "exec")
            .map(|tool| tool.definition().description)
    };

    let (tools, engine) = build_workspace_tools_and_engine(&ws_str, ApprovalMode::AutoEdit, None)
        .expect("无 shell 装配失败");
    assert_eq!(terminal_of(&tools), None, "无可用 shell 时不得装配 exec");
    assert_eq!(engine.shell_kind(), None);

    for (shell, name) in [
        (
            ResolvedShell::new(ShellKind::Pwsh, r"C:\Program Files\PowerShell\7\pwsh.exe"),
            "PowerShell 7",
        ),
        (
            ResolvedShell::new(ShellKind::GitBash, MOCK_WIN_GIT_BIN_BASH),
            "Git Bash",
        ),
        (ResolvedShell::new(ShellKind::Sh, "/bin/sh"), "/bin/sh"),
        (ResolvedShell::new(ShellKind::Bash, "/bin/bash"), "bash"),
        (ResolvedShell::new(ShellKind::Zsh, "/usr/bin/zsh"), "zsh"),
    ] {
        let (tools, engine) =
            build_workspace_tools_and_engine(&ws_str, ApprovalMode::AutoEdit, Some(&shell))
                .expect("装配失败");
        let description = terminal_of(&tools).expect("有 shell 快照时必须装配 exec");
        assert!(description.contains(name), "{description}");
        assert_eq!(engine.shell_kind(), Some(shell.kind), "{:?}", shell.kind);
    }
}

#[test]
fn terminal_shell_assembly_git_bash_uses_posix_syntax_and_allows_builtin_read_only() {
    let tmp = temp_dir("shell-pref-a8-asm");
    let ws = tmp.workspace("ws");
    let canonical_ws = workspace_sandbox::strip_display_path(&fs::canonicalize(&ws).unwrap())
        .to_string_lossy()
        .into_owned();
    let git_shell = ResolvedShell::new(ShellKind::GitBash, MOCK_WIN_GIT_BIN_BASH);
    let (git_tools, git_engine) =
        build_workspace_tools_and_engine(&canonical_ws, ApprovalMode::AutoEdit, Some(&git_shell))
            .expect("Git Bash 装配失败");
    let git_term_def = git_tools
        .iter()
        .find(|t| t.definition().name == "exec")
        .expect("应装配 exec")
        .definition();
    assert!(git_term_def.description.contains("Git Bash"));
    assert!(git_term_def.description.contains("forward slashes"));
    assert_eq!(git_engine.shell_kind(), Some(ShellKind::GitBash));

    let args = json!({ "command": "git status --short" });
    assert_eq!(
        git_engine.evaluate(&BeforeToolCall {
            session_id: "s-a8",
            step_index: 0,
            tool_use_id: "tu-git-1",
            tool_name: "exec",
            capability: agent_core::ToolCapability::ShellExec,
            paths: Vec::new(),
            command: Some("git status --short".into()),
            arguments: &args,
        }),
        ToolHookDecision::Allow
    );
    assert_eq!(ShellSyntax::Posix, ShellSyntax::Posix);
}

#[tokio::test]
async fn terminal_shell_preference_git_bash_aligns_description_and_approval_key_end_to_end() {
    let tmp = temp_dir("shell-pref-a8-gitbash");
    let ws = tmp.workspace("ws");
    let canonical_ws =
        normalize_trust_path_key(&fs::canonicalize(&ws).unwrap().to_string_lossy()).unwrap();
    let (base_url, recorded_reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "tu_cargo_always",
            "exec",
            json!({ "command": "cargo version" }),
        ),
        anthropic_sse_text("cargo turn done"),
    ])
    .await;

    let runtime = make_runtime_with_shell_probe(
        &tmp,
        "zach-agent-t068-a8-git",
        "mock-ant-a8-git",
        base_url,
        "sk-ant-t068-a8-git-key",
        Arc::new(MockShellProbe::windows_all()),
    )
    .await;

    runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::GitBash),
        })
        .await
        .unwrap();

    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "在 Git Bash 下执行 cargo version".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch1,
        )
        .await
        .unwrap();

    let ev1 = stream1.wait_for_approval(1).await;
    let opt_id = match &ev1.event {
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            remember_options,
            ..
        } => {
            assert_eq!(tool_use_id, "tu_cargo_always");
            remember_options[0].option_id.clone()
        }
        other => panic!("预期审批请求，实际：{other:?}"),
    };
    assert!(
        resolve_approval(
            &runtime,
            &ack1.session_id,
            &ack1.run_id,
            "tu_cargo_always",
            ApprovalDecisionDto::ApproveAndRemember {
                option_id: opt_id,
                scope: RememberScope::Session,
            },
        )
        .await
    );
    stream1.wait_finished().await;

    {
        let reqs = recorded_reqs.lock().unwrap();
        let body = reqs[0].body_json();
        let term_desc = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "exec")
            .and_then(|t| t["description"].as_str())
            .expect("应向模型下发 exec");
        assert!(
            term_desc.contains("Git Bash"),
            "偏好 gitBash 时工具描述必须为 Git Bash：{term_desc}"
        );
    }

    let policy = PersistentPolicyConfig::default();
    let policy_arc = Arc::new(RwLock::new(policy.clone()));
    let git_shell = ResolvedShell::new(ShellKind::GitBash, MOCK_WIN_GIT_BIN_BASH);
    let pwsh_shell = ResolvedShell::new(ShellKind::Pwsh, MOCK_WIN_GIT_BIN_BASH);
    let git_trust = Arc::new(RuntimeTrustView::new(
        ack1.session_id.clone(),
        Some(canonical_ws.clone()),
        Some(ShellKind::GitBash),
        Arc::clone(runtime.session_trust()),
        Arc::clone(&policy_arc),
    ));
    let (_, git_engine) = build_tools_and_engine_with_runtime_services(
        Some(&canonical_ws),
        ApprovalMode::AutoEdit,
        &policy,
        git_trust,
        &[],
        Some(&git_shell),
        WorkspaceRuntimeServices::default(),
    )
    .unwrap();

    let pwsh_trust = Arc::new(RuntimeTrustView::new(
        ack1.session_id.clone(),
        Some(canonical_ws.clone()),
        Some(ShellKind::Pwsh),
        Arc::clone(runtime.session_trust()),
        policy_arc,
    ));
    let (_, pwsh_engine) = build_tools_and_engine_with_runtime_services(
        Some(&canonical_ws),
        ApprovalMode::AutoEdit,
        &policy,
        pwsh_trust,
        &[],
        Some(&pwsh_shell),
        WorkspaceRuntimeServices::default(),
    )
    .unwrap();

    let probe_args = json!({ "command": "cargo version -v" });
    let probe_call = BeforeToolCall {
        session_id: &ack1.session_id,
        step_index: 1,
        tool_use_id: "tu-check",
        tool_name: "exec",
        capability: agent_core::ToolCapability::ShellExec,
        paths: Vec::new(),
        command: Some("cargo version -v".into()),
        arguments: &probe_args,
    };
    assert_eq!(
        git_engine.evaluate(&probe_call),
        ToolHookDecision::Allow,
        "会话信任规则键必须绑定在 ShellKind::GitBash"
    );
    assert!(
        matches!(
            pwsh_engine.evaluate(&probe_call),
            ToolHookDecision::RequireApproval(_)
        ),
        "GitBash 下授予的规则在 Pwsh 下不得命中"
    );
}

#[tokio::test]
async fn terminal_shell_preference_windows_powershell_falls_back_b1_bypass_to_ask() {
    let tmp = temp_dir("shell-pref-a8-ps51-b1");
    let ws = tmp.workspace("ws");
    let b1_bypass = r#"git status "x\" ; Remove-Item -Recurse src ; #""#;
    let (base_url, recorded_reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use("tu_ps_b1", "exec", json!({ "command": b1_bypass })),
        anthropic_sse_text("ps b1 turn done"),
    ])
    .await;

    let runtime = make_runtime_with_shell_probe(
        &tmp,
        "zach-agent-t068-a8-ps51",
        "mock-ant-a8-ps51",
        base_url,
        "sk-ant-t068-a8-ps51-key",
        Arc::new(MockShellProbe::windows_all()),
    )
    .await;

    runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::WindowsPowerShell),
        })
        .await
        .unwrap();
    runtime
        .save_security_policy(SaveSecurityPolicyInput {
            default_mode: ApprovalMode::AutoEdit,
            protected_paths: vec!["**/.env".into()],
        })
        .await
        .unwrap();

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "验证 Windows PowerShell 下 B1 回落 Ask".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch,
        )
        .await
        .unwrap();
    let ev = stream.wait_for_approval(1).await;
    assert!(matches!(
        &ev.event,
        ChatStreamEvent::ApprovalRequested { tool_use_id, .. } if tool_use_id == "tu_ps_b1"
    ));
    assert!(
        resolve_approval(
            &runtime,
            &ack.session_id,
            &ack.run_id,
            "tu_ps_b1",
            ApprovalDecisionDto::Deny {
                feedback: Some("B1 回落审批拒绝".into()),
            },
        )
        .await
    );
    stream.wait_finished().await;

    let reqs = recorded_reqs.lock().unwrap();
    let body = reqs[0].body_json();
    let term_desc = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "exec")
        .and_then(|t| t["description"].as_str())
        .expect("应向模型下发 exec");
    assert!(
        term_desc.contains("Windows PowerShell 5.1"),
        "偏好 windowsPowerShell 时工具描述必须为 Windows PowerShell 5.1：{term_desc}"
    );
}

#[cfg(windows)]
#[tokio::test]
async fn terminal_shell_preference_git_bash_executes_command_end_to_end_on_windows() {
    if terminal_pty::probe_git_bash(&terminal_pty::HostShellProbe).is_none() {
        assert!(
            std::env::var_os("CI").is_none(),
            "Windows CI 上必须探测到 Git Bash"
        );
        return;
    }
    let live_tmp = temp_dir("shell-pref-live-gitbash");
    let live_ws = live_tmp.workspace("ws");
    let (live_url, _) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "tu_live_git",
            "exec",
            json!({ "command": r#"printf '%s' "gitbash-live-ok""# }),
        ),
        anthropic_sse_text("live gitbash done"),
    ])
    .await;
    let live_rt = make_configured_runtime(&live_tmp, live_url, None, Vec::new()).await;
    live_rt
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::GitBash),
        })
        .await
        .expect("本机 Git Bash 可用时应切换成功");
    let (ch_live, stream_live) = capture_channel(None);
    live_rt
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "用 Git Bash 输出标记".into(),
                workspace_root: Some(live_ws.to_string_lossy().into_owned()),
                approval_mode: Some(ApprovalMode::FullAuto),
                ..Default::default()
            },
            ch_live,
        )
        .await
        .unwrap();
    let events = stream_live.wait_finished().await;
    let tool_finished = events.iter().find_map(|ev| match &ev.event {
        ChatStreamEvent::ToolCallFinished {
            tool_use_id,
            output,
            ..
        } if tool_use_id == "tu_live_git" => Some(output),
        _ => None,
    });
    let output = tool_finished.expect("应收到 Git Bash 执行完成事件");
    assert!(!output.is_error, "Git Bash 真实执行应成功：{output:?}");
    let joined = serde_json::to_string(output).unwrap();
    assert!(joined.contains("gitbash-live-ok"), "{joined}");
}
