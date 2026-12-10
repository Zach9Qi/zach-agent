use std::fs;
use std::sync::Arc;

use agent_core::{Tool, ToolCallContext};
use agent_runtime::{
    ApprovalDecisionDto, BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto, ChatStreamEvent,
    CustomPolicyRuleDto, DEFAULT_DENIED_PATH_PATTERNS, PersistentPolicyConfig, PolicyEffectKindDto,
    SaveSecurityPolicyInput, SendMessageInput, SessionApprovalHook, SetTerminalShellInput,
    TerminalShellPreferenceDto, WorkspaceBoundaryDto, build_workspace_tools_and_engine,
    build_workspace_tools_and_engine_with_policy,
};
use approval_policy::ShellSyntax;
use serde_json::json;
use tool_terminal::{ResolvedShell, ShellKind};

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};
use crate::common::{MOCK_WIN_GIT_BIN_BASH, MockShellProbe};

#[cfg(windows)]
use super::support::make_configured_runtime;
use super::support::{make_runtime_with_shell_probe, resolve_approval, temp_dir};

fn default_denied_patterns() -> Vec<String> {
    DEFAULT_DENIED_PATH_PATTERNS
        .iter()
        .map(|p| (*p).to_owned())
        .collect()
}

/// T-067 A10：宿主装配随本轮 shell 快照变化——无可用 shell 不装配 `terminal_exec`，
/// 有快照时工具描述与策略命令语法取同一 `ShellKind`。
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
            .find(|tool| tool.definition().name == "terminal_exec")
            .map(|tool| tool.definition().description)
    };

    let (tools, engine) =
        build_workspace_tools_and_engine(&ws_str, &[], None).expect("无 shell 装配失败");
    assert_eq!(
        terminal_of(&tools),
        None,
        "无可用 shell 时不得装配 terminal_exec"
    );
    assert_eq!(engine.config().command_syntax, ShellSyntax::PowerShell);

    for (shell, name, syntax) in [
        (
            ResolvedShell::new(ShellKind::Pwsh, r"C:\Program Files\PowerShell\7\pwsh.exe"),
            "PowerShell 7",
            ShellSyntax::PowerShell,
        ),
        (
            ResolvedShell::new(ShellKind::GitBash, MOCK_WIN_GIT_BIN_BASH),
            "Git Bash",
            ShellSyntax::Posix,
        ),
        (
            ResolvedShell::new(ShellKind::Sh, "/bin/sh"),
            "/bin/sh",
            ShellSyntax::Posix,
        ),
        (
            ResolvedShell::new(ShellKind::Bash, "/bin/bash"),
            "bash",
            ShellSyntax::Posix,
        ),
        (
            ResolvedShell::new(ShellKind::Zsh, "/usr/bin/zsh"),
            "zsh",
            ShellSyntax::Posix,
        ),
    ] {
        let (tools, engine) =
            build_workspace_tools_and_engine(&ws_str, &[], Some(&shell)).expect("装配失败");
        let description = terminal_of(&tools).expect("有 shell 快照时必须装配 terminal_exec");
        assert!(description.contains(name), "{description}");
        assert_eq!(engine.config().command_syntax, syntax, "{:?}", shell.kind);
    }
}

/// T-068 A8-1（装配层）：Git Bash 装配出的工具描述、启动 kind 与 `command_syntax == Posix` 一致，
/// 且持久化 Allow `git status*` 放行。
#[test]
fn terminal_shell_assembly_git_bash_uses_posix_syntax_and_allows_git_status_policy() {
    let tmp = temp_dir("shell-pref-a8-asm");
    let ws = tmp.workspace("ws");
    let canonical_ws = workspace_sandbox::strip_display_path(&fs::canonicalize(&ws).unwrap())
        .to_string_lossy()
        .into_owned();
    let allow_git_policy = PersistentPolicyConfig {
        builtin_defaults: BuiltinToolDefaultsDto {
            terminal_exec: BuiltinToolPolicyActionDto::Ask,
            ..BuiltinToolDefaultsDto::default()
        },
        custom_rules: vec![CustomPolicyRuleDto {
            id: "allow-git-status".into(),
            effect: PolicyEffectKindDto::Allow,
            risk_level: None,
            tool_name: Some("terminal_exec".into()),
            workspace_boundary: WorkspaceBoundaryDto::Any,
            path_pattern: None,
            command_pattern: Some("git status*".into()),
            reason: "允许只读 git status".into(),
        }],
        denied_path_patterns: default_denied_patterns(),
    };
    let git_shell = ResolvedShell::new(ShellKind::GitBash, MOCK_WIN_GIT_BIN_BASH);
    let (git_tools, git_engine) = build_workspace_tools_and_engine_with_policy(
        &canonical_ws,
        &allow_git_policy,
        &[],
        Some(&git_shell),
    )
    .expect("Git Bash 装配失败");
    let git_term_def = git_tools
        .iter()
        .find(|t| t.definition().name == "terminal_exec")
        .expect("应装配 terminal_exec")
        .definition();
    assert!(git_term_def.description.contains("Git Bash"));
    assert!(git_term_def.description.contains("正斜杠"));
    assert_eq!(git_engine.config().command_syntax, ShellSyntax::Posix);
    let git_status_call = ToolCallContext {
        session_id: "s-a8".into(),
        step_index: 0,
        tool_use_id: "tu-git-1".into(),
        tool_name: "terminal_exec".into(),
        arguments: json!({ "command": "git status --short" }),
    };
    assert_eq!(
        git_engine.evaluate_decision(&git_status_call),
        agent_core::ToolHookDecision::Allow
    );
}

/// T-068 A8-1（端到端）：偏好 `gitBash` 时，下发给模型的工具描述为 Git Bash，
/// 且审批授予 Always 后会话规则键绑定 `ShellKind::GitBash`（不误命中 `Pwsh`）。
#[tokio::test]
async fn terminal_shell_preference_git_bash_aligns_description_and_approval_key_end_to_end() {
    let tmp = temp_dir("shell-pref-a8-gitbash");
    let ws = tmp.workspace("ws");
    let canonical_ws = workspace_sandbox::strip_display_path(&fs::canonicalize(&ws).unwrap())
        .to_string_lossy()
        .into_owned();
    let (base_url, recorded_reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "tu_git_always",
            "terminal_exec",
            json!({ "command": "git status" }),
        ),
        anthropic_sse_text("git turn done"),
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
    runtime
        .save_security_policy(SaveSecurityPolicyInput {
            builtin_defaults: BuiltinToolDefaultsDto {
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            custom_rules: Vec::new(),
            denied_path_patterns: default_denied_patterns(),
        })
        .await
        .unwrap();

    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "在 Git Bash 下检查 git status".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .unwrap();

    let ev1 = stream1.wait_for_approval(1).await;
    assert!(matches!(
        &ev1.event,
        ChatStreamEvent::ApprovalRequested { tool_use_id, .. } if tool_use_id == "tu_git_always"
    ));
    assert!(resolve_approval(
        &runtime,
        &ack1.session_id,
        &ack1.run_id,
        "tu_git_always",
        ApprovalDecisionDto::Always,
        None,
    ));
    stream1.wait_finished().await;

    {
        let reqs = recorded_reqs.lock().unwrap();
        let body = reqs[0].body_json();
        let term_desc = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "terminal_exec")
            .and_then(|t| t["description"].as_str())
            .expect("应向模型下发 terminal_exec");
        assert!(
            term_desc.contains("Git Bash"),
            "偏好 gitBash 时工具描述必须为 Git Bash：{term_desc}"
        );
    }

    let git_shell = ResolvedShell::new(ShellKind::GitBash, MOCK_WIN_GIT_BIN_BASH);
    let (_, ask_engine) = build_workspace_tools_and_engine_with_policy(
        &canonical_ws,
        &PersistentPolicyConfig {
            builtin_defaults: BuiltinToolDefaultsDto {
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            custom_rules: Vec::new(),
            denied_path_patterns: default_denied_patterns(),
        },
        &[],
        Some(&git_shell),
    )
    .unwrap();
    let probe_call = ToolCallContext {
        session_id: ack1.session_id.clone(),
        step_index: 1,
        tool_use_id: "tu-check".into(),
        tool_name: "terminal_exec".into(),
        arguments: json!({ "command": "git status -s" }),
    };
    let git_hook = SessionApprovalHook::new(
        ack1.session_id.clone(),
        canonical_ws.clone(),
        Arc::clone(&ask_engine),
        Arc::clone(runtime.session_approvals()),
        Some(ShellKind::GitBash),
    );
    assert_eq!(
        git_hook.evaluate_decision(&probe_call),
        agent_core::ToolHookDecision::Allow,
        "会话规则键必须绑定在 ShellKind::GitBash"
    );
    let pwsh_hook = SessionApprovalHook::new(
        ack1.session_id.clone(),
        canonical_ws,
        Arc::clone(&ask_engine),
        Arc::clone(runtime.session_approvals()),
        Some(ShellKind::Pwsh),
    );
    assert!(
        matches!(
            pwsh_hook.evaluate_decision(&probe_call),
            agent_core::ToolHookDecision::RequireApproval { .. }
        ),
        "GitBash 下授予的规则在 Pwsh 下不得命中"
    );
}

/// T-068 A8-2：偏好 `windowsPowerShell` 且持久化策略含 `Allow terminal_exec git status*` 时，
/// T-067 的 B1 绕过串必须回落 `Ask`（独立 SSE 服务端，Linux/Windows 均运行）。
#[tokio::test]
async fn terminal_shell_preference_windows_powershell_falls_back_b1_allow_rule_to_ask() {
    let tmp = temp_dir("shell-pref-a8-ps51-b1");
    let ws = tmp.workspace("ws");
    let b1_bypass = r#"git status "x\" ; Remove-Item -Recurse src ; #""#;
    let (base_url, recorded_reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use("tu_ps_b1", "terminal_exec", json!({ "command": b1_bypass })),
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
            builtin_defaults: BuiltinToolDefaultsDto {
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            custom_rules: vec![CustomPolicyRuleDto {
                id: "allow-git-status".into(),
                effect: PolicyEffectKindDto::Allow,
                risk_level: None,
                tool_name: Some("terminal_exec".into()),
                workspace_boundary: WorkspaceBoundaryDto::Any,
                path_pattern: None,
                command_pattern: Some("git status*".into()),
                reason: "允许只读 git status".into(),
            }],
            denied_path_patterns: default_denied_patterns(),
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
    assert!(resolve_approval(
        &runtime,
        &ack.session_id,
        &ack.run_id,
        "tu_ps_b1",
        ApprovalDecisionDto::Deny,
        Some("B1 回落审批拒绝"),
    ));
    stream.wait_finished().await;

    let reqs = recorded_reqs.lock().unwrap();
    let body = reqs[0].body_json();
    let term_desc = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "terminal_exec")
        .and_then(|t| t["description"].as_str())
        .expect("应向模型下发 terminal_exec");
    assert!(
        term_desc.contains("Windows PowerShell 5.1"),
        "偏好 windowsPowerShell 时工具描述必须为 Windows PowerShell 5.1：{term_desc}"
    );
}

/// T-068 A8-3（Windows 专属）：设置偏好 `gitBash` 后，下一轮命令真正经宿主机 Git Bash 执行并返回输出。
#[cfg(windows)]
#[tokio::test]
async fn terminal_shell_preference_git_bash_executes_command_end_to_end_on_windows() {
    if tool_terminal::probe_git_bash(&tool_terminal::HostShellProbe).is_none() {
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
            "terminal_exec",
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
