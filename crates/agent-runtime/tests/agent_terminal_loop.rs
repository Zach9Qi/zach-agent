//! T-091（ADR-0026 第 4 节）Agent 终端工具闭环、持久 `cwd` 沙箱重评、`terminal_read_user` 禁 `always`
//! 与回退/取消端到端集成测试。

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use agent_core::{RiskLevel, ToolCallContext, ToolHookDecision};
use agent_runtime::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto,
    ChatRuntime, ChatStreamEvent, CustomConnectionDto, IpcErrorCode, PersistentPolicyConfig,
    ProtocolKindDto, ProviderPresetIdDto, ResolveApprovalInput, RewindSessionInput,
    RunFinishedOutcomeDto, SaveProviderProfileInput, SendMessageInput, SessionApprovalHook,
    TerminalCreateInput, TerminalRoleDto, ToolResultContentDto,
    build_workspace_tools_and_engine_with_runtime_services,
};
use serde_json::json;
use terminal_pty::{
    CreateSessionOptions, ResolvedShell, SanitizerConfig, ShellKind, ShellPreference, TerminalRole,
    resolve_host_shell,
};
use tool_terminal::{TERMINAL_TOOL_NAME, parse_running_terminal_id};

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};
use crate::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

fn host_shell() -> ResolvedShell {
    resolve_host_shell(ShellPreference::Auto)
        .resolved
        .expect("宿主机应至少探测到一个可用 shell")
}

fn sleep_cmd(shell: &ResolvedShell, secs: u32) -> String {
    match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => format!("Start-Sleep -Seconds {secs}"),
        _ => format!("sleep {secs}"),
    }
}

async fn make_configured_runtime(tag: &str, base_url: String) -> (TempDir, ChatRuntime) {
    let tmp = TempDir::created("agent-term", tag, Some("config"));
    let creds = Arc::new(TestCredentialStore::with_driver(
        "zach-agent-t091-test",
        Arc::new(MemoryDriver::default()),
    ));
    let runtime = ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client())
        .expect("构造 ChatRuntime 失败");
    runtime
        .save_provider_profile(SaveProviderProfileInput {
            id: "ant-t091".into(),
            name: "Anthropic T-091".into(),
            preset: ProviderPresetIdDto::Custom,
            custom: Some(CustomConnectionDto {
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url,
                auth_mode: None,
                include_usage: None,
            }),
            api_key: Some("sk-ant-t091-test-key".into()),
            clear_api_key: false,
            max_output_tokens: None,
            synced_models: vec!["claude-sonnet-4-5".into()],
            custom_models: Vec::new(),
            model_context_windows: Default::default(),
            activate: Some(true),
            preferred_model: Some("claude-sonnet-4-5".into()),
        })
        .await
        .expect("保存测试 provider 失败");
    (tmp, runtime)
}

fn canonical_str(path: &Path) -> String {
    workspace_sandbox::canonicalize_workspace_root(&path.to_string_lossy()).expect("规范化目录失败")
}

#[tokio::test]
async fn persistent_cwd_cd_outside_escalates_high_and_cd_secrets_denies() {
    let tmp = TempDir::created("agent-term", "cwd-reeval", Some("config"));
    let ws = tmp.workspace("ws");
    let secrets_dir = ws.join("secrets");
    fs::create_dir_all(&secrets_dir).expect("创建 secrets 目录失败");
    let ws_canon = canonical_str(&ws);
    let outside_canon = canonical_str(ws.parent().expect("存在父目录"));
    let secrets_canon = canonical_str(&secrets_dir);

    let shell = host_shell();
    let pty = Arc::new(terminal_pty::PtyManager::new());
    let policy = PersistentPolicyConfig::default();
    assert_eq!(
        policy.builtin_defaults.terminal_exec,
        BuiltinToolPolicyActionDto::Allow
    );

    let (_tools, engine) = build_workspace_tools_and_engine_with_runtime_services(
        &ws_canon,
        &policy,
        &[],
        &[],
        Some(&shell),
        None,
        Some(Arc::clone(&pty)),
    )
    .expect("装配工作区工具失败");

    let store = Arc::new(agent_runtime::SessionApprovalStore::new());
    let hook = SessionApprovalHook::new(
        "sess_cwd".into(),
        ws_canon.clone(),
        Arc::clone(&engine),
        Arc::clone(&store),
        Some(shell.kind),
    )
    .with_pty(Arc::clone(&pty));

    // 1. 创建一个已处于工作区外目录（模拟前序 `cd ..`）的持久 Agent PTY
    let outside_pty = pty
        .create_session(CreateSessionOptions {
            session_id: Some("sess_cwd".into()),
            role: TerminalRole::Agent,
            shell: shell.clone(),
            cwd: outside_canon.into(),
            cols: Some(100),
            rows: Some(30),
            base_env: None,
            sanitizer: SanitizerConfig::default(),
        })
        .expect("创建区外 PTY 失败");

    let call_omit_cwd = ToolCallContext {
        session_id: "sess_cwd".into(),
        step_index: 1,
        tool_use_id: "tu_outside".into(),
        tool_name: TERMINAL_TOOL_NAME.into(),
        arguments: json!({ "command": "echo escaped" }),
    };
    let decision = hook.evaluate_decision(&call_omit_cwd);
    assert!(
        matches!(
            decision,
            ToolHookDecision::RequireApproval {
                risk_level: RiskLevel::High,
                ..
            }
        ),
        "持久 Agent PTY 位于区外目录时，省略 cwd 必须升格 High 风险审批击穿工具级 Allow，实际：{decision:?}"
    );
    pty.close_session(&outside_pty.terminal_id).unwrap();

    // 2. 创建一个位于 `secrets/`（命中 denied_path_patterns）的持久 Agent PTY
    let secrets_pty = pty
        .create_session(CreateSessionOptions {
            session_id: Some("sess_cwd".into()),
            role: TerminalRole::Agent,
            shell,
            cwd: secrets_canon.into(),
            cols: Some(100),
            rows: Some(30),
            base_env: None,
            sanitizer: SanitizerConfig::default(),
        })
        .expect("创建 secrets PTY 失败");

    let deny_decision = hook.evaluate_decision(&call_omit_cwd);
    assert!(
        matches!(deny_decision, ToolHookDecision::Deny { .. }),
        "持久 Agent PTY 位于禁用目录 secrets/ 时，省略 cwd 必须硬拒绝 Deny，实际：{deny_decision:?}"
    );
    pty.close_session(&secrets_pty.terminal_id).unwrap();
    pty.shutdown_all();
}

#[tokio::test]
async fn end_to_end_cd_outside_in_pty_triggers_high_approval_and_blocks_always() {
    let (base_url, _reqs) = spawn_sse_server(vec![
        // 第 1 步：cd .. 移出工作区（工作区内默认 Allow）
        anthropic_sse_tool_use("tu_cd_out", "terminal_exec", json!({ "command": "cd .." })),
        // 第 2 步：省略 cwd 复用持久 PTY 执行 echo -> 必须触发 High 风险审批
        anthropic_sse_tool_use(
            "tu_after_cd",
            "terminal_exec",
            json!({ "command": "echo outside_ok" }),
        ),
        anthropic_sse_text("done"),
    ])
    .await;

    let (tmp, runtime) = make_configured_runtime("e2e-cd-out", base_url).await;
    let ws = tmp.workspace("ws");

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "测试持久 cwd 越界重评".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("发起对话失败");

    let ev = stream.wait_for_approval(1).await;
    match &ev.event {
        ChatStreamEvent::ApprovalRequested {
            tool_use_id,
            risk_level,
            ..
        } => {
            assert_eq!(tool_use_id, "tu_after_cd");
            assert_eq!(
                *risk_level,
                ApprovalRiskLevelDto::High,
                "cd .. 后省略 cwd 必须升格 High 风险"
            );
        }
        other => panic!("期望 ApprovalRequested，实际：{other:?}"),
    }

    // High 风险禁止升级 Always
    let always_err = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "tu_after_cd".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect_err("高风险越界持久化 cwd 必须拒绝 Always");
    assert_eq!(always_err.code, IpcErrorCode::InvalidInput);

    // 改为 Once 放行完成
    let once_ack = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "tu_after_cd".into(),
            decision: ApprovalDecisionDto::Once,
            reason: None,
        })
        .expect("Once 放行失败");
    assert!(once_ack.resolved);

    stream.wait_finished().await;
    runtime.shutdown_terminals();
}

#[tokio::test]
async fn terminal_read_user_defaults_to_ask_forbids_always_and_agent_lacks_write_input() {
    let (base_url, recorded_reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "tu_read_user",
            "terminal_read_user",
            json!({ "terminal_id": "term_1", "lines": 40 }),
        ),
        anthropic_sse_text("已读取用户终端"),
    ])
    .await;

    let (tmp, runtime) = make_configured_runtime("read-user-ask", base_url).await;
    let ws = tmp.workspace("ws");

    // 确认默认策略中 terminal_read_user 为 Ask
    let defaults = BuiltinToolDefaultsDto::default();
    assert_eq!(defaults.terminal_read_user, BuiltinToolPolicyActionDto::Ask);

    // 创建一个全局 User 终端（首个创建拿到 term_1）
    let user_term = runtime
        .terminal_create(TerminalCreateInput {
            session_id: None,
            cwd: Some(ws.to_string_lossy().into_owned()),
            cols: Some(100),
            rows: Some(30),
        })
        .await
        .expect("创建用户终端失败");
    assert_eq!(user_term.terminal_id, "term_1");
    assert_eq!(user_term.role, TerminalRoleDto::User);

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "查看用户终端输出".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("发起对话失败");

    // 1. 触发默认 Ask 审批
    let ev = stream.wait_for_approval(1).await;
    assert!(matches!(
        &ev.event,
        ChatStreamEvent::ApprovalRequested { tool_use_id, tool_name, .. }
            if tool_use_id == "tu_read_user" && tool_name == "terminal_read_user"
    ));

    // 2. 尝试升级 Always 必须被硬拒绝（SessionAlwaysScope::Disabled）
    let always_err = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "tu_read_user".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect_err("terminal_read_user 必须禁止升级为会话始终允许");
    assert_eq!(always_err.code, IpcErrorCode::InvalidInput);

    // 3. 单次允许通过并完成轮次
    let once_ack = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "tu_read_user".into(),
            decision: ApprovalDecisionDto::Once,
            reason: None,
        })
        .expect("Once 放行失败");
    assert!(once_ack.resolved);
    stream.wait_finished().await;

    // 4. 校验下发给模型的工具清单含 5 项终端工具且严禁包含 terminal_write_input
    let reqs = recorded_reqs.lock().unwrap();
    let tool_names: Vec<String> = reqs[0].body_json()["tools"]
        .as_array()
        .expect("tools 应为数组")
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    for expected in [
        "terminal_exec",
        "terminal_list",
        "terminal_read",
        "terminal_read_user",
        "terminal_interrupt",
    ] {
        assert!(
            tool_names.iter().any(|n| n == expected),
            "模型工具清单缺少 `{expected}`：{tool_names:?}"
        );
    }
    assert!(
        !tool_names.iter().any(|n| n == "terminal_write_input"),
        "Agent 侧严禁暴露 terminal_write_input：{tool_names:?}"
    );

    runtime.shutdown_terminals();
}

#[tokio::test]
async fn background_exec_emits_bound_and_rewind_terminates_background_agent_pty() {
    let shell = host_shell();
    let (base_url, _reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "tu_bg_srv",
            "terminal_exec",
            json!({ "command": sleep_cmd(&shell, 25), "background": true }),
        ),
        anthropic_sse_text("后台任务已启动"),
    ])
    .await;

    let (tmp, runtime) = make_configured_runtime("bg-rewind", base_url).await;
    let ws = tmp.workspace("ws");

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "启动后台服务".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("发起对话失败");

    stream.wait_finished().await;
    let events = stream.snapshot();

    let bound_tid = events
        .iter()
        .find_map(|env| match &env.event {
            ChatStreamEvent::ToolTerminalBound {
                tool_use_id,
                terminal_id,
                ..
            } if tool_use_id == "tu_bg_srv" => Some(terminal_id.clone()),
            _ => None,
        })
        .expect("必须收到 ToolTerminalBound 事件");

    let finished_text = events
        .iter()
        .find_map(|env| match &env.event {
            ChatStreamEvent::ToolCallFinished {
                tool_use_id,
                output,
                ..
            } if tool_use_id == "tu_bg_srv" => {
                assert!(
                    !output.is_error,
                    "后台启动 ToolCallFinished 必须为 is_error=false"
                );
                let text = output
                    .content
                    .iter()
                    .filter_map(|c| match c {
                        ToolResultContentDto::Text { text } => Some(text.as_str()),
                        ToolResultContentDto::Image { .. } => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                Some(text)
            }
            _ => None,
        })
        .expect("必须收到 ToolCallFinished 事件");
    assert_eq!(
        parse_running_terminal_id(&finished_text),
        Some(bound_tid.as_str())
    );
    assert!(
        runtime.pty_manager().get_session_meta(&bound_tid).is_ok(),
        "轮次结束后后台 Agent PTY 应继续存活"
    );

    // 另建一个绑定本会话的 User 终端，验证 rewind 只终止 Agent PTY 而保留 User PTY
    let user_term = runtime
        .terminal_create(TerminalCreateInput {
            session_id: Some(ack.session_id.clone()),
            cwd: Some(ws.to_string_lossy().into_owned()),
            cols: Some(80),
            rows: Some(24),
        })
        .await
        .expect("创建用户终端失败");

    let detail = runtime
        .get_session_detail(agent_runtime::SessionIdInput {
            session_id: ack.session_id.clone(),
        })
        .await
        .expect("读取会话详情失败");
    let first_user_msg_id = detail.messages[0].id.clone();

    runtime
        .rewind_session(RewindSessionInput {
            session_id: ack.session_id.clone(),
            message_id: first_user_msg_id,
        })
        .await
        .expect("回退会话失败");

    assert!(
        runtime.pty_manager().get_session_meta(&bound_tid).is_err(),
        "rewind_session 必须终止本会话后台 Agent PTY"
    );
    assert!(
        runtime
            .pty_manager()
            .get_session_meta(&user_term.terminal_id)
            .is_ok(),
        "rewind_session 必须保留用户终端"
    );

    runtime.shutdown_terminals();
}

#[tokio::test]
async fn cancel_run_cancels_in_flight_pty_terminal_exec() {
    let shell = host_shell();
    let (base_url, _reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "tu_cancel_pty",
            "terminal_exec",
            json!({ "command": sleep_cmd(&shell, 25), "timeout_ms": 20_000 }),
        ),
        anthropic_sse_text("不应到达"),
    ])
    .await;

    let (tmp, runtime) = make_configured_runtime("cancel-pty", base_url).await;
    let ws = tmp.workspace("ws");

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "运行长命令再取消".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("发起对话失败");

    // 等待 ToolTerminalBound 出现表明命令已派发入 PTY
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline {
        let bound = stream.snapshot().iter().any(|env| {
            matches!(
                &env.event,
                ChatStreamEvent::ToolTerminalBound { tool_use_id, .. } if tool_use_id == "tu_cancel_pty"
            )
        });
        if bound {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let cancel_ack = runtime
        .cancel_run(agent_runtime::CancelRunInput {
            session_id: ack.session_id.clone(),
            run_id: Some(ack.run_id.clone()),
        })
        .expect("cancel_run 失败");
    assert!(cancel_ack.accepted);

    stream.wait_finished().await;
    let outcome = stream
        .snapshot()
        .into_iter()
        .find_map(|env| match env.event {
            ChatStreamEvent::RunFinished { outcome, .. } => Some(outcome),
            _ => None,
        });
    assert_eq!(outcome, Some(RunFinishedOutcomeDto::Cancelled));
    runtime.shutdown_terminals();
}
