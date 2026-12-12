//! T-093（ADR-0026 第 3–4 节）单一真 PTY 引擎与全局用户终端按需读取端到端集成测试：
//! 覆盖 `terminal_exec` 一次性真 PTY 双轨输出与 SGR 历史持久化、不污染用户终端列表、
//! 未绑定工作区会话按需 `terminal_list`/`terminal_read` 及其 `Allow`/`Ask`/`Deny` 策略联动、
//! 超时/取消零残留与显式越界 `cwd` 高风险审批边界。

use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use agent_runtime::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto,
    CancelRunInput, ChatRuntime, ChatStreamEvent, CustomConnectionDto, IpcErrorCode,
    ProtocolKindDto, ProviderPresetIdDto, ResolveApprovalInput, RunFinishedOutcomeDto,
    SaveProviderProfileInput, SaveSecurityPolicyInput, SendMessageInput, SessionIdInput,
    SetTerminalShellInput, TerminalCreateInput, TerminalShellPreferenceDto, TerminalWriteInput,
    ToolResultContentDto,
};
use serde_json::json;
use terminal_pty::{ResolvedShell, ShellKind, ShellPreference, resolve_host_shell};

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};
use crate::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

fn host_shell() -> ResolvedShell {
    #[cfg(windows)]
    {
        resolve_host_shell(ShellPreference::WindowsPowerShell)
            .resolved
            .expect("Windows 宿主机应存在 Windows PowerShell 5.1")
    }
    #[cfg(not(windows))]
    {
        for pref in [ShellPreference::Bash, ShellPreference::Zsh] {
            if let Some(shell) = resolve_host_shell(pref).resolved
                && shell.kind.supports_osc633_integration()
            {
                return shell;
            }
        }
        resolve_host_shell(ShellPreference::Auto)
            .resolved
            .expect("宿主机应至少探测到一个可用 shell")
    }
}

fn sleep_cmd(shell: &ResolvedShell, secs: u32) -> String {
    match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => format!("Start-Sleep -Seconds {secs}"),
        _ => format!("sleep {secs}"),
    }
}

fn color_and_secret_cmd(shell: &ResolvedShell, secret: &str) -> String {
    match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => format!(
            r#"Write-Output ("$([char]27)[32mINLINE_GREEN_OK$([char]27)[0m"); Write-Output ("Authorization: Bearer " + '{secret}')"#
        ),
        _ => format!(
            "printf '\\033[32mINLINE_GREEN_OK\\033[0m\\nAuthorization: Bearer %s\\n' '{secret}'"
        ),
    }
}

async fn make_configured_runtime(tag: &str, base_url: String) -> (TempDir, ChatRuntime) {
    let tmp = TempDir::created("agent-term", tag, Some("config"));
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t093-test",
        Arc::new(MemoryDriver::default()),
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败");
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-t093".into(),
            name: "Anthropic T-093".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: None,
                include_usage: None,
            }),
            api_key: Some("sk-ant-t093-test-key".into()),
            clear_api_key: false,
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: Vec::new(),
            model_overrides: Default::default(),
            activate: Some(true),
            preferred_model: Some("claude-sonnet-4-5".into()),
        })
        .await
        .expect("保存测试 provider 失败");
    #[cfg(windows)]
    {
        runtime
            .set_terminal_shell(SetTerminalShellInput {
                shell: Some(TerminalShellPreferenceDto::WindowsPowerShell),
            })
            .await
            .expect("配置 Windows 测试 shell 失败");
    }
    #[cfg(unix)]
    {
        let pref = match host_shell().kind {
            ShellKind::Bash => Some(TerminalShellPreferenceDto::Bash),
            ShellKind::Zsh => Some(TerminalShellPreferenceDto::Zsh),
            _ => None,
        };
        if let Some(shell_pref) = pref {
            runtime
                .set_terminal_shell(SetTerminalShellInput {
                    shell: Some(shell_pref),
                })
                .await
                .expect("配置 Unix 测试 shell 失败");
        }
    }
    (tmp, runtime)
}

#[tokio::test]
async fn terminal_exec_ephemeral_pty_streams_sgr_persists_display_text_and_never_creates_user_tabs()
{
    let shell = host_shell();
    let secret = "sk-ant-api03-LOOPSECRET999888777666555444";
    let (base_url, recorded_reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "tu_color_1",
            "exec",
            json!({ "command": color_and_secret_cmd(&shell, secret) }),
        ),
        anthropic_sse_text("执行完成"),
    ])
    .await;

    let (tmp, runtime) = make_configured_runtime("ephemeral-dual", base_url).await;
    let ws = tmp.workspace("ws");

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "跑一条彩色命令".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("发起对话失败");

    stream.wait_finished().await;
    let events = stream.snapshot();

    // 1. ToolCallFinished 必须同时携带纯文本 content 与保留 SGR 色彩的 display_text，且两者均脱敏
    let finished = events
        .iter()
        .find_map(|env| match &env.event {
            ChatStreamEvent::ToolCallFinished {
                tool_use_id,
                output,
                ..
            } if tool_use_id == "tu_color_1" => Some(output.clone()),
            _ => None,
        })
        .expect("必须收到 ToolCallFinished");
    assert!(!finished.is_error);
    let plain = match finished.content.first() {
        Some(ToolResultContentDto::Text { text }) => text.as_str(),
        other => panic!("期望 Text 输出，实际：{other:?}"),
    };
    assert!(plain.contains("INLINE_GREEN_OK"), "{plain}");
    assert!(!plain.contains('\x1b'), "纯文本不得含 ANSI：{plain:?}");
    assert!(!plain.contains(secret) && plain.contains("[REDACTED]"));

    let display = finished
        .display_text
        .as_deref()
        .expect("有输出时 display_text 必须存在");
    assert!(
        (display.contains("\x1b[32m") || display.contains("\x1b[0;32m"))
            && display.contains("INLINE_GREEN_OK"),
        "display_text 应保留安全 SGR 绿色：{display:?}"
    );
    assert!(!display.contains(secret) && display.contains("[REDACTED]"));

    // 2. 发往模型第二步请求的 ToolResult 绝不含 ANSI 或 display_text，且已脱敏
    {
        let reqs = recorded_reqs.lock().unwrap();
        assert_eq!(reqs.len(), 2);
        let req2 = reqs[1].body_json();
        let tool_result_str = serde_json::to_string(
            req2["messages"]
                .as_array()
                .expect("messages 应为数组")
                .last()
                .expect("应存在 ToolResult 消息"),
        )
        .unwrap();
        assert!(tool_result_str.contains("INLINE_GREEN_OK"));
        assert!(
            !tool_result_str.contains("\\u001b["),
            "模型 ToolResult 不得含 ANSI"
        );
        assert!(
            !tool_result_str.contains(secret) && tool_result_str.contains("[REDACTED]"),
            "模型 ToolResult 不得含明文凭据：{tool_result_str}"
        );
    }

    // 3. 持久化历史回放（get_session_detail）同样保留 display_text 色彩与脱敏
    let detail = runtime
        .get_session_detail(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .expect("读取会话详情失败");
    let persisted_out = detail
        .messages
        .iter()
        .flat_map(|m| m.steps.iter())
        .flat_map(|s| s.tool_calls.iter())
        .find(|tc| tc.tool_use_id == "tu_color_1")
        .and_then(|tc| tc.output.as_ref())
        .expect("历史步骤中必须存在 tu_color_1 输出");
    let persisted_display = persisted_out
        .display_text
        .as_deref()
        .expect("历史回放应保留 display_text");
    assert!(
        persisted_display.contains("32m") && persisted_display.contains("INLINE_GREEN_OK"),
        "{persisted_display:?}"
    );
    assert!(!persisted_display.contains(secret));

    // 4. Agent 一次性 PTY 绝不在用户终端列表中留下任何标签或残留会话
    assert!(
        runtime.terminal_list_sessions().unwrap().is_empty(),
        "Agent 命令执行完毕后终端面板必须保持 0 个残留会话"
    );

    runtime.shutdown_terminals();
}

async fn create_human_terminal_with_marker(
    runtime: &agent_runtime::ChatRuntime,
    cwd: &std::path::Path,
    marker: &str,
    secret: &str,
) -> String {
    let user_term = runtime
        .terminal_create(TerminalCreateInput {
            cwd: Some(cwd.to_string_lossy().into_owned()),
            cols: Some(100),
            rows: Some(30),
        })
        .await
        .expect("创建全局用户终端失败");
    runtime
        .terminal_write_input(TerminalWriteInput {
            terminal_id: user_term.terminal_id.clone(),
            data: format!("echo {marker} {secret}\r"),
        })
        .await
        .expect("写入用户终端失败");

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let plain = runtime
            .pty_manager()
            .read_plain_text(&user_term.terminal_id, Some(80))
            .unwrap_or_default();
        if plain.contains(marker) {
            return user_term.terminal_id;
        }
        assert!(Instant::now() < deadline, "等待用户终端输出超时: {plain:?}");
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

async fn save_terminals_action(
    runtime: &agent_runtime::ChatRuntime,
    action: BuiltinToolPolicyActionDto,
) {
    runtime
        .save_security_policy(SaveSecurityPolicyInput {
            builtin_defaults: BuiltinToolDefaultsDto {
                terminals: action,
                ..Default::default()
            },
            custom_rules: Vec::new(),
            denied_path_patterns: runtime.get_security_policy().denied_path_patterns,
        })
        .await
        .expect("保存 terminals 策略失败");
}

fn find_tool_finished_output(
    events: &[agent_runtime::ChatStreamEnvelope],
    target_tool_use_id: &str,
) -> agent_runtime::ToolOutputDto {
    events
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ToolCallFinished {
                tool_use_id,
                output,
                ..
            } if tool_use_id == target_tool_use_id => Some(output.clone()),
            _ => None,
        })
        .expect("必须收到目标工具完成事件")
}

#[tokio::test]
async fn terminals_defaults_to_allow_works_in_unbound_sessions_and_honors_ask_and_deny_policy() {
    let secret = "ghp_0123456789abcdefghijklmnopqrstuvwxyzABCD";
    let (base_url, recorded_reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use("tu_list_1", "terminals", json!({})),
        anthropic_sse_tool_use(
            "tu_read_1",
            "terminals",
            json!({ "id": "term_1", "lines": 40 }),
        ),
        anthropic_sse_text("已读取用户终端"),
        anthropic_sse_tool_use(
            "tu_read_ask_1",
            "terminals",
            json!({ "id": "term_1", "lines": 20 }),
        ),
        anthropic_sse_tool_use(
            "tu_read_ask_2",
            "terminals",
            json!({ "id": "term_1", "lines": 20 }),
        ),
        anthropic_sse_text("审批后读取完成"),
        anthropic_sse_tool_use(
            "tu_read_deny_1",
            "terminals",
            json!({ "id": "term_1", "lines": 20 }),
        ),
        anthropic_sse_text("已被策略拒绝"),
    ])
    .await;

    let (tmp, runtime) = make_configured_runtime("unbound-read-policy", base_url).await;
    let ws = tmp.workspace("ws");

    // 1. 默认策略：全部 7 项内置工具均为 Allow（含 terminals）
    let defaults = BuiltinToolDefaultsDto::default();
    assert_eq!(defaults.terminals, BuiltinToolPolicyActionDto::Allow);
    assert_eq!(defaults.exec, BuiltinToolPolicyActionDto::Allow);

    // 2. 人类启动全局用户终端并执行含凭据命令
    let tid = create_human_terminal_with_marker(&runtime, &ws, "HUMAN_DEV_LOG_READY", secret).await;
    assert_eq!(tid, "term_1");

    // 3. 未绑定工作区会话默认直接放行 terminal_list 与 terminal_read，不暴露写/执行工具
    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "帮我看看我终端里跑的服务日志".into(),
                workspace_root: None,
            },
            ch1,
        )
        .await
        .expect("未绑定会话发起失败");
    stream1.wait_finished().await;
    let events1 = stream1.snapshot();
    assert!(
        !events1
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. })),
        "默认 Allow 下读取用户终端不应弹审批"
    );
    let read_out_1 = find_tool_finished_output(&events1, "tu_read_1");
    assert!(!read_out_1.is_error);
    let read_text_1 = match read_out_1.content.first() {
        Some(ToolResultContentDto::Text { text }) => text.as_str(),
        _ => "",
    };
    assert!(read_text_1.contains("HUMAN_DEV_LOG_READY"), "{read_text_1}");
    assert!(
        !read_text_1.contains(secret) && read_text_1.contains("[REDACTED]"),
        "读取用户终端必须全量脱敏：{read_text_1}"
    );
    {
        let reqs = recorded_reqs.lock().unwrap();
        let body0 = reqs[0].body_json();
        let tool_names: Vec<&str> = body0["tools"]
            .as_array()
            .expect("tools 应为数组")
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert_eq!(tool_names, vec!["terminals"]);
    }

    // 4. 在设置中把 terminals 改为 Ask：未绑定会话支持单次与 Always（ToolName）审批
    save_terminals_action(&runtime, BuiltinToolPolicyActionDto::Ask).await;
    let (ch2, stream2) = capture_channel(None);
    let ack2 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "再看两次终端日志".into(),
                workspace_root: None,
            },
            ch2,
        )
        .await
        .expect("轮次 2 发起失败");
    let approval_ev = stream2.wait_for_approval(1).await;
    match &approval_ev.event {
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            tool_name,
            ..
        } => {
            assert_eq!(tool_use_id, "tu_read_ask_1");
            assert_eq!(tool_name, "terminals");
        }
        other => panic!("期望 ApprovalRequested，实际：{other:?}"),
    }
    let always_ack = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack2.session_id.clone(),
            run_id: ack2.run_id.clone(),
            tool_use_id: "tu_read_ask_1".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect("terminals 设为 Ask 后应允许在会话内升级为 Always");
    assert!(always_ack.resolved);
    stream2.wait_finished().await;
    let approvals_in_turn2 = stream2
        .snapshot()
        .into_iter()
        .filter(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. }))
        .count();
    assert_eq!(
        approvals_in_turn2, 1,
        "升级 Always 后同会话第二次 terminals 必须自动放行"
    );

    // 5. 把 terminals 改为 Deny：清空会话记忆并直接拒绝，不触发审批
    save_terminals_action(&runtime, BuiltinToolPolicyActionDto::Deny).await;
    let (ch3, stream3) = capture_channel(None);
    let _ack3 = runtime
        .send_message(
            SendMessageInput {
                session_id: Some(ack1.session_id.clone()),
                content: "再次读取终端".into(),
                workspace_root: None,
            },
            ch3,
        )
        .await
        .expect("轮次 3 发起失败");
    stream3.wait_finished().await;
    let events3 = stream3.snapshot();
    assert!(
        !events3
            .iter()
            .any(|e| matches!(e.event, ChatStreamEvent::ApprovalRequested { .. })),
        "Deny 策略不得触发审批"
    );
    let denied_out = find_tool_finished_output(&events3, "tu_read_deny_1");
    assert!(denied_out.is_error, "Deny 必须返回 is_error = true");

    runtime.shutdown_terminals();
}

#[tokio::test]
async fn terminal_exec_explicit_outside_cwd_and_removed_params_enforce_high_risk() {
    let (base_url, _reqs) = spawn_sse_server(vec![
        // 测试显式越界 cwd 升格 High（禁 Always，Once 放行）+ 拒绝已移除参数
        anthropic_sse_tool_use(
            "tu_outside",
            "exec",
            json!({ "command": "echo outside_ok", "cwd": ".." }),
        ),
        anthropic_sse_tool_use(
            "tu_bad_param",
            "exec",
            json!({ "command": "echo nope", "background": true }),
        ),
        anthropic_sse_text("越界与非法参数收尾"),
    ])
    .await;

    let (tmp, runtime) = make_configured_runtime("zero-residue-risk", base_url).await;
    let ws = tmp.workspace("ws");
    fs::create_dir_all(ws.join("secrets")).expect("创建 secrets 目录");

    let (ch1, stream1) = capture_channel(None);
    let ack1 = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "越界与非法参数测试".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch1,
        )
        .await
        .expect("发起测试失败");

    // 显式越界 cwd -> High 风险审批，禁 Always
    let ev = stream1.wait_for_approval(1).await;
    match &ev.event {
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            risk_level,
            ..
        } => {
            assert_eq!(tool_use_id, "tu_outside");
            assert_eq!(*risk_level, ApprovalRiskLevelDto::High);
        }
        other => panic!("期望 High 风险审批，实际：{other:?}"),
    }
    let err = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack1.session_id.clone(),
            run_id: ack1.run_id.clone(),
            tool_use_id: "tu_outside".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect_err("High 风险越界 cwd 必须禁止 Always");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);

    runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack1.session_id.clone(),
            run_id: ack1.run_id.clone(),
            tool_use_id: "tu_outside".into(),
            decision: ApprovalDecisionDto::Once,
            reason: None,
        })
        .expect("Once 放行失败");

    stream1.wait_finished().await;
    let events1 = stream1.snapshot();
    let bad_param_out = events1
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ToolCallFinished {
                tool_use_id,
                output,
                ..
            } if tool_use_id == "tu_bad_param" => Some(output.clone()),
            _ => None,
        })
        .expect("应收到 tu_bad_param 报错");
    assert!(bad_param_out.is_error);
    assert!(runtime.terminal_list_sessions().unwrap().is_empty());

    runtime.shutdown_terminals();
}

#[tokio::test]
async fn terminal_exec_timeout_enforces_zero_residue() {
    let shell = host_shell();
    let (base_url, _reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "tu_timeout",
            "exec",
            json!({ "command": sleep_cmd(&shell, 20), "timeout_ms": 1_000 }),
        ),
        anthropic_sse_text("超时收尾"),
    ])
    .await;

    let (tmp, runtime) = make_configured_runtime("zero-residue-timeout", base_url).await;
    let ws = tmp.workspace("ws");

    let (ch, stream) = capture_channel(None);
    let _ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "短超时自动终止测试".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("发起超时测试失败");

    stream.wait_finished().await;
    let events = stream.snapshot();
    let timeout_out = events
        .iter()
        .find_map(|e| match &e.event {
            ChatStreamEvent::ToolCallFinished {
                tool_use_id,
                output,
                ..
            } if tool_use_id == "tu_timeout" => Some(output.clone()),
            _ => None,
        })
        .expect("应收到 tu_timeout 超时结果");
    assert!(
        timeout_out.is_error,
        "超时必须返回 is_error = true 并终止进程树"
    );
    let timeout_text = match timeout_out.content.first() {
        Some(ToolResultContentDto::Text { text }) => text.as_str(),
        _ => "",
    };
    assert!(timeout_text.contains("timeout "), "{timeout_text}");
    assert!(runtime.terminal_list_sessions().unwrap().is_empty());

    runtime.shutdown_terminals();
}

#[tokio::test]
async fn terminal_exec_cancel_run_enforces_zero_residue() {
    let shell = host_shell();
    let (base_url, _reqs) = spawn_sse_server(vec![anthropic_sse_tool_use(
        "tu_cancel",
        "exec",
        json!({ "command": sleep_cmd(&shell, 20), "timeout_ms": 20_000 }),
    )])
    .await;

    let (tmp, runtime) = make_configured_runtime("zero-residue-cancel", base_url).await;
    let ws = tmp.workspace("ws");

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "运行可取消命令".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("发起取消测试失败");
    let wait_start = Instant::now();
    while !stream.snapshot().iter().any(|e| {
        matches!(
            &e.event,
            ChatStreamEvent::ToolCallStarted { tool_use_id, .. } if tool_use_id == "tu_cancel"
        )
    }) {
        assert!(
            wait_start.elapsed() < Duration::from_secs(5),
            "等待工具启动超时"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
    let cancel_ack = runtime
        .cancel_run(CancelRunInput {
            session_id: ack.session_id.clone(),
            run_id: Some(ack.run_id.clone()),
        })
        .expect("取消运行失败");
    assert!(cancel_ack.accepted);

    stream.wait_finished().await;
    assert!(stream.snapshot().iter().any(|e| matches!(
        &e.event,
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Cancelled,
            ..
        }
    )));
    assert!(runtime.terminal_list_sessions().unwrap().is_empty());

    runtime.shutdown_terminals();
}

#[tokio::test]
async fn exec_spill_log_persists_per_session_and_is_deleted_on_delete_session() {
    let shell = host_shell();
    let flood_cmd = if matches!(shell.kind, ShellKind::Pwsh | ShellKind::WindowsPowerShell) {
        "[Console]::Out.WriteLine('SPILL_START'); $line = 'X' * 120; 1..450 | ForEach-Object { [Console]::Out.WriteLine($line) }; [Console]::Out.WriteLine('SPILL_END')"
    } else {
        "awk 'BEGIN { print \"SPILL_START\"; for (i = 0; i < 450; i++) printf \"%0120d\\n\", i; print \"SPILL_END\" }'"
    };
    let (base_url, _reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use("tu_spill_1", "exec", json!({ "command": flood_cmd })),
        anthropic_sse_text("完成大输出"),
    ])
    .await;

    let (tmp, runtime) = make_configured_runtime("spill-cleanup", base_url).await;
    let ws = tmp.workspace("ws");

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "运行海量输出命令".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("发起运行失败");
    stream.wait_finished().await;

    let out = find_tool_finished_output(&stream.snapshot(), "tu_spill_1");
    assert!(!out.is_error);
    let out_text = match out.content.first() {
        Some(ToolResultContentDto::Text { text }) => text.as_str(),
        _ => "",
    };
    let marker = "full log saved to ";
    let idx = out_text
        .find(marker)
        .unwrap_or_else(|| panic!("应包含溢写路径提示: {out_text}"));
    let rest = &out_text[idx + marker.len()..];
    let log_path_str = rest
        .split(" (use read")
        .next()
        .expect("应可提取溢写日志路径");
    let log_path = std::path::PathBuf::from(log_path_str);
    assert!(log_path.is_file(), "溢写日志文件必须真实落盘: {log_path:?}");
    let log_dir = log_path.parent().expect("应有父目录").to_path_buf();

    let deleted = runtime
        .delete_session(SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .expect("删除会话失败");
    assert!(deleted.deleted);
    assert!(
        !log_dir.exists(),
        "delete_session 后必须清理该会话的受控执行日志目录: {log_dir:?}"
    );
    runtime.shutdown_terminals();
}
