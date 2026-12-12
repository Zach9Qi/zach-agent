use std::fs;
use std::sync::Arc;

use agent_core::RememberPayload;
use agent_runtime::{
    AuthModeDto, ChatRuntime, IpcErrorCode, ReasoningEffortDto, SendMessageInput, SetMaxStepsInput,
    SetReasoningEffortInput, SetTerminalShellInput, TerminalShellKindDto,
    TerminalShellPreferenceDto, TerminalShellSyntaxDto,
};
use serde_json::Value;
use terminal_pty::{ShellKind, ShellProbe};

use crate::common::http_mock::{MockReply, anthropic_sse_text, capture_channel, spawn_http_server};
use crate::common::{
    MOCK_WIN_GIT_BIN_BASH, MOCK_WIN_GIT_USR_BASH, MOCK_WIN_PS51, MOCK_WIN_PWSH, MemoryDriver,
    MockShellProbe, TestCredentialStore, no_proxy_client,
};

use super::support::{custom_anthropic_profile_input, temp_dir};

fn grant_pwsh_git_status(runtime: &ChatRuntime, session_id: &str, canonical_ws: &str) {
    let _ = runtime.session_trust().apply_remember_payload(
        session_id,
        Some(canonical_ws),
        Some(ShellKind::Pwsh),
        &[],
        &RememberPayload::CommandPrefix {
            shell: ShellKind::Pwsh,
            prefix: vec!["cargo".to_owned(), "test".to_owned()],
        },
    );
}

#[tokio::test]
async fn terminal_shell_windows_validation_approval_clearing_and_settings_preservation() {
    let tmp = temp_dir("terminal-shell-a6-win");
    let ws = tmp.workspace("ws");
    let canonical_ws = workspace_sandbox::strip_display_path(&fs::canonicalize(&ws).unwrap())
        .to_string_lossy()
        .into_owned();
    let probe = Arc::new(MockShellProbe::windows_all());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t068-a6-win",
        Arc::new(MemoryDriver::default()),
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .unwrap()
        .with_shell_probe(Arc::clone(&probe) as Arc<dyn ShellProbe>);

    // 1. 初始自动状态：Windows 依次列出 pwsh、windowsPowerShell、gitBash，effective 为 pwsh。
    let initial = runtime.get_terminal_shells().await.unwrap();
    assert_eq!(initial.selected, None);
    assert!(!initial.selected_unavailable);
    assert_eq!(
        initial.options.iter().map(|o| o.id).collect::<Vec<_>>(),
        vec![
            TerminalShellKindDto::Pwsh,
            TerminalShellKindDto::WindowsPowerShell,
            TerminalShellKindDto::GitBash,
        ]
    );
    assert!(
        initial
            .options
            .iter()
            .all(|o| o.available && o.path.is_some())
    );
    let eff = initial.effective.as_ref().expect("应解析到 pwsh");
    assert_eq!(eff.id, TerminalShellKindDto::Pwsh);
    assert_eq!(eff.syntax, TerminalShellSyntaxDto::PowerShell);
    assert_eq!(eff.path.as_deref(), Some(MOCK_WIN_PWSH));

    grant_pwsh_git_status(&runtime, "sess-a", &canonical_ws);
    grant_pwsh_git_status(&runtime, "sess-b", &canonical_ws);

    // 2. 跨平台 id（bash/zsh）返回 INVALID_INPUT，不写 settings.json，不清空规则。
    for cross in [
        TerminalShellPreferenceDto::Bash,
        TerminalShellPreferenceDto::Zsh,
    ] {
        assert_eq!(
            runtime
                .set_terminal_shell(SetTerminalShellInput { shell: Some(cross) })
                .await
                .unwrap_err()
                .code,
            IpcErrorCode::InvalidInput
        );
    }
    assert!(!tmp.settings_path().exists());
    assert!(runtime.session_trust().has_any_for_session("sess-a"));
    assert!(runtime.session_trust().has_any_for_session("sess-b"));

    // 3. 生效 kind 不变（Auto->Pwsh 显式设为 Pwsh）：写盘但不清空会话规则。
    let explicit_pwsh = runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::Pwsh),
        })
        .await
        .unwrap();
    assert_eq!(explicit_pwsh, runtime.get_terminal_shells().await.unwrap());
    assert_eq!(
        explicit_pwsh.selected,
        Some(TerminalShellPreferenceDto::Pwsh)
    );
    assert!(runtime.session_trust().has_any_for_session("sess-a"));
    assert!(runtime.session_trust().has_any_for_session("sess-b"));

    // 4. 不可用 id 返回 INVALID_INPUT 且不写盘、不清规则。
    probe.set_files(&[MOCK_WIN_PWSH, MOCK_WIN_PS51]);
    let disk_before_unavail = fs::read_to_string(tmp.settings_path()).unwrap();
    assert_eq!(
        runtime
            .set_terminal_shell(SetTerminalShellInput {
                shell: Some(TerminalShellPreferenceDto::GitBash),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        fs::read_to_string(tmp.settings_path()).unwrap(),
        disk_before_unavail
    );
    assert!(runtime.session_trust().has_any_for_session("sess-a"));

    // 5. 恢复 Git Bash 可用并切换：生效 kind 变化清空全部会话规则，切回 pwsh 不复活。
    probe.set_files(&[
        MOCK_WIN_PWSH,
        MOCK_WIN_PS51,
        MOCK_WIN_GIT_BIN_BASH,
        MOCK_WIN_GIT_USR_BASH,
    ]);
    let switched = runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::GitBash),
        })
        .await
        .unwrap();
    assert_eq!(switched, runtime.get_terminal_shells().await.unwrap());
    assert_eq!(switched.selected, Some(TerminalShellPreferenceDto::GitBash));
    assert!(!switched.selected_unavailable);
    assert_eq!(
        switched
            .effective
            .as_ref()
            .map(|e| (e.id, e.syntax, e.path.as_deref())),
        Some((
            TerminalShellKindDto::GitBash,
            TerminalShellSyntaxDto::Posix,
            Some(MOCK_WIN_GIT_BIN_BASH),
        ))
    );
    assert!(!runtime.session_trust().has_any_for_session("sess-a"));
    assert!(!runtime.session_trust().has_any_for_session("sess-b"));

    runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::Pwsh),
        })
        .await
        .unwrap();
    assert!(!runtime.session_trust().has_any_for_session("sess-a"));

    // 6. 切回 gitBash，再调用 set_max_steps / set_reasoning_effort，settings.json 保留 terminalShell。
    runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::GitBash),
        })
        .await
        .unwrap();
    runtime
        .set_max_steps(SetMaxStepsInput {
            max_steps: Some(40),
        })
        .await
        .unwrap();
    runtime
        .set_reasoning_effort(SetReasoningEffortInput {
            effort: Some(ReasoningEffortDto::High),
        })
        .await
        .unwrap();
    let disk_json: Value =
        serde_json::from_str(&fs::read_to_string(tmp.settings_path()).unwrap()).unwrap();
    assert_eq!(disk_json["terminalShell"], "gitBash");
    assert_eq!(disk_json["maxSteps"], 40);
    assert_eq!(disk_json["reasoningEffort"], "high");
}

#[tokio::test]
async fn terminal_shell_uninstall_fallback_and_auto_reset_preserve_session_rules() {
    let tmp = temp_dir("terminal-shell-a6-fallback");
    let ws = tmp.workspace("ws");
    let canonical_ws = workspace_sandbox::strip_display_path(&fs::canonicalize(&ws).unwrap())
        .to_string_lossy()
        .into_owned();
    let probe = Arc::new(MockShellProbe::windows_all());
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t068-a6-fb",
        Arc::new(MemoryDriver::default()),
    ));
    let (base_url, recorded_reqs) = spawn_http_server(vec![
        MockReply::sse(anthropic_sse_text("fallback turn ok")),
        MockReply::sse(anthropic_sse_text("auto turn ok")),
    ])
    .await;

    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .unwrap()
        .with_shell_probe(Arc::clone(&probe) as Arc<dyn ShellProbe>);
    let mut prof = custom_anthropic_profile_input(
        "ant-shell",
        "Anthropic Shell",
        base_url,
        AuthModeDto::ApiKey,
        &["claude-sonnet-4-5"],
        &[],
        Some("sk-ant-shell-key"),
    );
    prof.activate = Some(true);
    prof.preferred_model = Some("claude-sonnet-4-5".into());
    runtime.save_provider_profile(prof).await.unwrap();
    runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::GitBash),
        })
        .await
        .unwrap();

    // 1. 模拟 Git Bash 被卸载：selectedUnavailable: true、回退 pwsh、不改写 settings.json，下一轮装配 PowerShell 7。
    probe.set_files(&[MOCK_WIN_PWSH, MOCK_WIN_PS51]);
    let after_uninstall = runtime.get_terminal_shells().await.unwrap();
    assert_eq!(
        after_uninstall.selected,
        Some(TerminalShellPreferenceDto::GitBash)
    );
    assert!(after_uninstall.selected_unavailable);
    assert_eq!(
        after_uninstall.effective.as_ref().map(|e| e.id),
        Some(TerminalShellKindDto::Pwsh)
    );
    let disk_after_read: Value =
        serde_json::from_str(&fs::read_to_string(tmp.settings_path()).unwrap()).unwrap();
    assert_eq!(disk_after_read["terminalShell"], "gitBash");

    let (ch_fb, _) = capture_channel(None);
    let (_, handle_fb) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "卸载回退自动测试".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch_fb,
        )
        .await
        .unwrap();
    handle_fb.await.unwrap();
    let desc_fb = recorded_reqs.lock().unwrap()[0].body_json()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "exec")
        .and_then(|t| t["description"].as_str())
        .unwrap()
        .to_owned();
    assert!(desc_fb.contains("PowerShell 7"), "{desc_fb}");

    // 2. 改为自动（null）：生效 kind 仍为 Pwsh -> 不清空会话规则，且 null 落盘，下一轮按自动装配。
    grant_pwsh_git_status(&runtime, "sess-keep", &canonical_ws);
    let reset_auto = runtime
        .set_terminal_shell(SetTerminalShellInput { shell: None })
        .await
        .unwrap();
    assert_eq!(reset_auto, runtime.get_terminal_shells().await.unwrap());
    assert_eq!(reset_auto.selected, None);
    assert!(!reset_auto.selected_unavailable);
    assert_eq!(
        reset_auto.effective.as_ref().map(|e| e.id),
        Some(TerminalShellKindDto::Pwsh)
    );
    assert!(runtime.session_trust().has_any_for_session("sess-keep"));
    let disk_auto: Value =
        serde_json::from_str(&fs::read_to_string(tmp.settings_path()).unwrap()).unwrap();
    assert_eq!(disk_auto["terminalShell"], Value::Null);

    let (ch_auto, _) = capture_channel(None);
    let (_, handle_auto) = runtime
        .spawn_message_run(
            SendMessageInput {
                session_id: None,
                content: "自动偏好测试".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
                approval_mode: None,
                ..Default::default()
            },
            ch_auto,
        )
        .await
        .unwrap();
    handle_auto.await.unwrap();
    let desc_auto = recorded_reqs.lock().unwrap()[1].body_json()["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["name"] == "exec")
        .and_then(|t| t["description"].as_str())
        .unwrap()
        .to_owned();
    assert!(desc_auto.contains("PowerShell 7"), "{desc_auto}");
}

#[tokio::test]
async fn terminal_shell_unix_detection_filters_shells_and_rejects_windows_ids() {
    // Unix 平台探测：/etc/shells 仅暴露 bash/zsh，自动为 /bin/sh，拒绝 Windows id。
    let unix_tmp = temp_dir("terminal-shell-unix-a6");
    let unix_probe = Arc::new(MockShellProbe::unix_with_etc_shells(
        "/bin/sh\n/bin/bash\n/usr/bin/zsh\n/usr/bin/fish\n",
        &["/bin/bash", "/usr/bin/zsh", "/usr/bin/fish"],
    ));
    let unix_creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t068-unix-a6",
        Arc::new(MemoryDriver::default()),
    ));
    let unix_runtime =
        ChatRuntime::with_components(unix_tmp.config_dir(), unix_creds, no_proxy_client())
            .unwrap()
            .with_shell_probe(unix_probe);
    let unix_initial = unix_runtime.get_terminal_shells().await.unwrap();
    assert_eq!(unix_initial.selected, None);
    assert!(!unix_initial.selected_unavailable);
    assert_eq!(
        unix_initial
            .options
            .iter()
            .map(|o| o.id)
            .collect::<Vec<_>>(),
        vec![TerminalShellKindDto::Bash, TerminalShellKindDto::Zsh]
    );
    assert_eq!(
        unix_initial
            .effective
            .as_ref()
            .map(|e| (e.id, e.path.as_deref())),
        Some((TerminalShellKindDto::Sh, Some("/bin/sh")))
    );
    assert_eq!(
        unix_runtime
            .set_terminal_shell(SetTerminalShellInput {
                shell: Some(TerminalShellPreferenceDto::Pwsh),
            })
            .await
            .unwrap_err()
            .code,
        IpcErrorCode::InvalidInput
    );
    let unix_bash = unix_runtime
        .set_terminal_shell(SetTerminalShellInput {
            shell: Some(TerminalShellPreferenceDto::Bash),
        })
        .await
        .unwrap();
    assert_eq!(unix_bash.selected, Some(TerminalShellPreferenceDto::Bash));
    assert_eq!(
        unix_bash
            .effective
            .as_ref()
            .map(|e| (e.id, e.path.as_deref())),
        Some((TerminalShellKindDto::Bash, Some("/bin/bash")))
    );
}
