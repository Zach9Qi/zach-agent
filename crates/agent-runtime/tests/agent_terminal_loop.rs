//! T-091（ADR-0026 第 4 节）Agent 终端工具闭环、持久 `cwd` 沙箱重评、`terminal_read_user` 禁 `always`
//! 与回退/取消端到端集成测试。

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use agent_core::{CancelSource, RiskLevel, ToolCallContext, ToolHookDecision, ToolProgress};
use agent_runtime::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, BuiltinToolDefaultsDto, BuiltinToolPolicyActionDto,
    ChatRuntime, ChatStreamEvent, CustomConnectionDto, IpcErrorCode, PersistentPolicyConfig,
    ProtocolKindDto, ProviderPresetIdDto, ResolveApprovalInput, RewindSessionInput,
    RunFinishedOutcomeDto, SaveProviderProfileInput, SaveSecurityPolicyInput, SendMessageInput,
    SessionApprovalHook, TerminalCreateInput, TerminalRoleDto, ToolResultContentDto,
    WorkspaceRuntimeServices, build_workspace_tools_and_engine_with_runtime_services,
};
#[cfg(unix)]
use agent_runtime::{SetTerminalShellInput, TerminalShellPreferenceDto};
use serde_json::json;
use terminal_pty::{
    CommandState, CreateSessionOptions, CwdTrust, ResolvedShell, SanitizerConfig, ShellKind,
    ShellPreference, TerminalRole, resolve_host_shell,
};
use tool_terminal::{ApprovedOmittedCwdStore, TERMINAL_TOOL_NAME, parse_running_terminal_id};

use crate::common::http_mock::{
    anthropic_sse_text, anthropic_sse_tool_use, capture_channel, spawn_sse_server,
};
use crate::common::{MemoryDriver, TempDir, TestCredentialStore, no_proxy_client};

fn host_shell() -> ResolvedShell {
    #[cfg(unix)]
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
                .expect("配置 Unix OSC 633 测试 shell 失败");
        }
    }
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
        WorkspaceRuntimeServices {
            pty_manager: Some(Arc::clone(&pty)),
            ..WorkspaceRuntimeServices::default()
        },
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

    // 等待 ToolTerminalBound 出现表明命令已派发入 PTY，并捕获 bound terminal_id
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut bound_tid: Option<String> = None;
    while tokio::time::Instant::now() < deadline {
        bound_tid = stream
            .snapshot()
            .into_iter()
            .find_map(|env| match env.event {
                ChatStreamEvent::ToolTerminalBound {
                    tool_use_id,
                    terminal_id,
                    ..
                } if tool_use_id == "tu_cancel_pty" => Some(terminal_id),
                _ => None,
            });
        if bound_tid.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let bound_tid = bound_tid.expect("取消前必须收到 ToolTerminalBound 事件");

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

    // 验证取消路径通过 RAII 守卫确实向 PTY 发送了 Ctrl+C 并干净恢复为 CommandState::Idle
    let idle_deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    loop {
        let meta = runtime
            .pty_manager()
            .get_session_meta(&bound_tid)
            .expect("取消后托管 PTY 应保持存活");
        if matches!(meta.command_state, CommandState::Idle) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < idle_deadline,
            "cancel_run 后 PTY 必须恢复 Idle，当前状态={:?}",
            meta.command_state
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    runtime.shutdown_terminals();
}

#[tokio::test]
async fn omitted_cwd_toctou_background_pty_finishing_outside_is_blocked_at_execute() {
    let tmp = TempDir::created("agent-term", "toctou-bg", Some("config"));
    let ws = tmp.workspace("ws");
    let ws_canon = canonical_str(&ws);
    let shell = host_shell();
    let pty = Arc::new(terminal_pty::PtyManager::new());
    let approved_cwds = Arc::new(ApprovedOmittedCwdStore::new());
    let policy = PersistentPolicyConfig::default();

    let (tools, engine) = build_workspace_tools_and_engine_with_runtime_services(
        &ws_canon,
        &policy,
        &[],
        &[],
        Some(&shell),
        WorkspaceRuntimeServices {
            pty_manager: Some(Arc::clone(&pty)),
            approved_omitted_cwds: Some(Arc::clone(&approved_cwds)),
            ..WorkspaceRuntimeServices::default()
        },
    )
    .expect("装配工作区工具失败");
    let exec_tool = tools
        .into_iter()
        .find(|t| t.definition().name == TERMINAL_TOOL_NAME)
        .expect("应装配 terminal_exec");

    let store = Arc::new(agent_runtime::SessionApprovalStore::new());
    let hook = SessionApprovalHook::new(
        "sess_toctou_a".into(),
        ws_canon,
        Arc::clone(&engine),
        store,
        Some(shell.kind),
    )
    .with_pty(Arc::clone(&pty))
    .with_approved_omitted_cwds(Arc::clone(&approved_cwds));

    // 1. 启动后台命令：短暂 sleep 后切出工作区到父目录（此时处于 Running）
    let move_cmd = match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            "Start-Sleep -Milliseconds 600; Set-Location .."
        }
        _ => "sleep 0.6 && cd ..",
    };
    let cancel = CancelSource::new();
    let bg_out = exec_tool
        .execute(
            ToolCallContext {
                session_id: "sess_toctou_a".into(),
                step_index: 0,
                tool_use_id: "tu_bg_cd".into(),
                tool_name: TERMINAL_TOOL_NAME.into(),
                arguments: json!({ "command": move_cmd, "background": true }),
            },
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("后台启动不应失败");
    let tid = parse_running_terminal_id(&match &bg_out.content[0] {
        agent_core::ToolResultContent::Text(t) => t.clone(),
        _ => panic!("期望文本输出"),
    })
    .expect("应返回 running: terminal_id")
    .to_owned();

    // 2. 在后台 PTY 仍为 Running 时评估省略 cwd 的新调用：before_tool 跳过忙碌终端返回 Allow（未登记区外凭证）
    let toctou_call = ToolCallContext {
        session_id: "sess_toctou_a".into(),
        step_index: 1,
        tool_use_id: "tu_toctou_exec".into(),
        tool_name: TERMINAL_TOOL_NAME.into(),
        arguments: json!({ "command": "echo SHOULD_NOT_RUN_OUTSIDE" }),
    };
    assert_eq!(
        hook.evaluate_decision(&toctou_call),
        ToolHookDecision::Allow,
        "忙碌期间省略 cwd 评估默认 Allow 且不写区外凭证"
    );

    // 3. 等待该 PTY 完成 cd .. 并回到工作区外 Idle
    let deadline = tokio::time::Instant::now() + Duration::from_secs(8);
    loop {
        let meta = pty.get_session_meta(&tid).unwrap();
        if matches!(meta.command_state, CommandState::Idle)
            && meta.cwd_trust == CwdTrust::Verified
            && !workspace_sandbox::paths_equivalent(&meta.cwd, &ws)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "等待后台 PTY 切出工作区并回到 Idle 超时：{meta:?}"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 4. 执行期复用该区外 PTY 时缺少一次性审批凭证，必须硬拒绝
    let exec_out = exec_tool
        .execute(toctou_call, cancel.token(), ToolProgress::noop())
        .await
        .expect("应返回业务错误而非运行时崩溃");
    assert!(
        exec_out.is_error,
        "未核准的区外持久 PTY 复用必须被执行期拒绝"
    );
    let err_text = match &exec_out.content[0] {
        agent_core::ToolResultContent::Text(t) => t.as_str(),
        _ => "",
    };
    assert!(
        err_text.contains("未经本次审批核准"),
        "拒绝文案应明确指出未经审批核准：{err_text}"
    );
    pty.shutdown_all();
}

#[tokio::test]
async fn resolve_approval_once_rejects_pty_moving_outside_while_pending() {
    let shell = host_shell();
    let (base_url, _reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "tu_once_1",
            "terminal_exec",
            json!({ "command": "echo init" }),
        ),
        anthropic_sse_tool_use(
            "tu_once_2",
            "terminal_exec",
            json!({ "command": "echo after_move" }),
        ),
        anthropic_sse_text("已处理"),
    ])
    .await;

    let (tmp, runtime) = make_configured_runtime("toctou-once", base_url).await;
    let ws = tmp.workspace("ws");
    // 将 terminal_exec 设为 Ask，使工作区内调用进入 Medium 审批挂起态
    runtime
        .save_security_policy(SaveSecurityPolicyInput {
            builtin_defaults: BuiltinToolDefaultsDto {
                terminal_exec: BuiltinToolPolicyActionDto::Ask,
                ..BuiltinToolDefaultsDto::default()
            },
            denied_path_patterns: agent_runtime::DEFAULT_DENIED_PATH_PATTERNS
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            custom_rules: Vec::new(),
        })
        .await
        .expect("保存安全策略失败");

    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "两步命令".into(),
                workspace_root: Some(ws.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("发起对话失败");

    // 1. 等待第一步审批并放行，以建立工作区内持久 Agent PTY
    let deadline1 = tokio::time::Instant::now() + Duration::from_secs(10);
    while tokio::time::Instant::now() < deadline1 {
        let seen = stream.snapshot().iter().any(|env| {
            matches!(
                &env.event,
                ChatStreamEvent::ApprovalRequested { tool_use_id, .. } if tool_use_id == "tu_once_1"
            )
        });
        if seen {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    let ack1 = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "tu_once_1".into(),
            decision: ApprovalDecisionDto::Once,
            reason: None,
        })
        .expect("第一步 Once 应成功");
    assert!(ack1.resolved);

    // 2. 等待第二步审批（此时为工作区内 Medium 风险）
    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut risk2 = None;
    while tokio::time::Instant::now() < deadline2 {
        risk2 = stream
            .snapshot()
            .into_iter()
            .find_map(|env| match env.event {
                ChatStreamEvent::ApprovalRequested {
                    tool_use_id,
                    risk_level,
                    ..
                } if tool_use_id == "tu_once_2" => Some(risk_level),
                _ => None,
            });
        if risk2.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(risk2, Some(ApprovalRiskLevelDto::Medium));

    // 3. 挂起期间将持久 Agent PTY 切至工作区外（模拟并发/后台目录漂移）
    let idle_meta = runtime
        .pty_manager()
        .find_idle_agent_session(&ack.session_id, Some(shell.kind))
        .expect("应存在已创建的空闲 Agent PTY");
    let cd_out = runtime
        .pty_manager()
        .run_agent_command(
            &idle_meta.terminal_id,
            match shell.kind {
                ShellKind::Pwsh | ShellKind::WindowsPowerShell => "Set-Location ..",
                _ => "cd ..",
            },
            Duration::from_secs(8),
            CancelSource::new().token(),
            None,
        )
        .await
        .expect("切至父目录失败");
    assert!(matches!(
        cd_out,
        terminal_pty::AgentCommandOutcome::Completed { exit_code: 0, .. }
    ));

    // 4. 此时点击 Once 必须因二次投影升格高风险而被拒绝，不得解锁挂起槽位
    let once_err = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "tu_once_2".into(),
            decision: ApprovalDecisionDto::Once,
            reason: None,
        })
        .expect_err("等待审批期间 PTY 漂移至工作区外后，Once 必须返回 InvalidInput");
    assert_eq!(once_err.code, IpcErrorCode::InvalidInput);

    // 5. 拒绝以正常收尾本轮
    let deny_ack = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "tu_once_2".into(),
            decision: ApprovalDecisionDto::Deny,
            reason: Some("目录漂移后拒绝".into()),
        })
        .expect("Deny 应成功");
    assert!(deny_ack.resolved);

    stream.wait_finished().await;
    runtime.shutdown_terminals();
}

#[tokio::test]
async fn untrusted_alternate_screen_escalates_high_preserves_deny_and_rejects_always() {
    let shell = host_shell();
    let enter_alt = match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            r#"[Console]::Write("$([char]27)[?1049h")"#
        }
        _ => "printf '\\033[?1049h'",
    };

    // Part A: 验证 SessionApprovalHook 升格 High 且保留 Deny 优先级
    let tmp = TempDir::created("agent-term", "alt-screen-hook", Some("config"));
    let ws = tmp.workspace("ws");
    let ws_canon = canonical_str(&ws);
    let pty = Arc::new(terminal_pty::PtyManager::new());
    let policy = PersistentPolicyConfig::default();
    let (_tools, engine) = build_workspace_tools_and_engine_with_runtime_services(
        &ws_canon,
        &policy,
        &[],
        &[],
        Some(&shell),
        WorkspaceRuntimeServices {
            pty_manager: Some(Arc::clone(&pty)),
            ..WorkspaceRuntimeServices::default()
        },
    )
    .expect("装配失败");
    let hook = SessionApprovalHook::new(
        "sess_alt".into(),
        ws_canon,
        engine,
        Arc::new(agent_runtime::SessionApprovalStore::new()),
        Some(shell.kind),
    )
    .with_pty(Arc::clone(&pty));

    let alt_meta = pty
        .create_session(CreateSessionOptions {
            session_id: Some("sess_alt".into()),
            role: TerminalRole::Agent,
            shell: shell.clone(),
            cwd: ws.clone(),
            cols: Some(100),
            rows: Some(30),
            base_env: None,
            sanitizer: SanitizerConfig::default(),
        })
        .expect("创建 Agent PTY 失败");
    let entered = pty
        .run_agent_command(
            &alt_meta.terminal_id,
            enter_alt,
            Duration::from_secs(8),
            CancelSource::new().token(),
            None,
        )
        .await
        .expect("进入 alt screen 失败");
    assert!(matches!(
        entered,
        terminal_pty::AgentCommandOutcome::Completed { exit_code: 0, .. }
    ));
    let after = pty.get_session_meta(&alt_meta.terminal_id).unwrap();
    assert!(
        after.alternate_screen && after.cwd_trust == CwdTrust::Untrusted,
        "前置状态须为 alternate_screen=true & cwd_trust=Untrusted：{after:?}"
    );

    // 普通命令即便 terminal_exec 默认 Allow 也必须升格 High 审批
    let normal_decision = hook.evaluate_decision(&ToolCallContext {
        session_id: "sess_alt".into(),
        step_index: 0,
        tool_use_id: "tu_alt_normal".into(),
        tool_name: TERMINAL_TOOL_NAME.into(),
        arguments: json!({ "command": "echo hi" }),
    });
    assert!(
        matches!(
            normal_decision,
            ToolHookDecision::RequireApproval {
                risk_level: RiskLevel::High,
                ..
            }
        ),
        "备用屏幕 + Untrusted 必须升格 RequireApproval(High)，实际：{normal_decision:?}"
    );

    // 命中高危基线 / Deny 的命令绝不可被降格为 RequireApproval（Deny 优先级保留）
    let deny_decision = hook.evaluate_decision(&ToolCallContext {
        session_id: "sess_alt".into(),
        step_index: 1,
        tool_use_id: "tu_alt_deny".into(),
        tool_name: TERMINAL_TOOL_NAME.into(),
        arguments: json!({ "command": "rm -rf /" }),
    });
    assert!(
        matches!(deny_decision, ToolHookDecision::Deny { .. }),
        "命中高危基线必须保持 Deny 优先级，实际：{deny_decision:?}"
    );
    pty.shutdown_all();
}

#[tokio::test]
async fn untrusted_alternate_screen_end_to_end_rejects_always() {
    let shell = host_shell();
    let enter_alt = match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            r#"[Console]::Write("$([char]27)[?1049h")"#
        }
        _ => "printf '\\033[?1049h'",
    };

    let (base_url, _reqs) = spawn_sse_server(vec![
        anthropic_sse_tool_use(
            "tu_enter_alt",
            "terminal_exec",
            json!({ "command": enter_alt }),
        ),
        anthropic_sse_tool_use(
            "tu_after_alt",
            "terminal_exec",
            json!({ "command": "echo hi" }),
        ),
        anthropic_sse_text("完成"),
    ])
    .await;
    let (tmp2, runtime) = make_configured_runtime("alt-screen-always", base_url).await;
    let ws2 = tmp2.workspace("ws");
    let (ch, stream) = capture_channel(None);
    let ack = runtime
        .send_message(
            SendMessageInput {
                session_id: None,
                content: "触发备用屏幕后执行".into(),
                workspace_root: Some(ws2.to_string_lossy().into_owned()),
            },
            ch,
        )
        .await
        .expect("发起对话失败");

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut seen_risk = None;
    while tokio::time::Instant::now() < deadline {
        seen_risk = stream
            .snapshot()
            .into_iter()
            .find_map(|env| match env.event {
                ChatStreamEvent::ApprovalRequested {
                    tool_use_id,
                    risk_level,
                    ..
                } if tool_use_id == "tu_after_alt" => Some(risk_level),
                _ => None,
            });
        if seen_risk.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(seen_risk, Some(ApprovalRiskLevelDto::High));

    let always_err = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "tu_after_alt".into(),
            decision: ApprovalDecisionDto::Always,
            reason: None,
        })
        .expect_err("untrusted_alternate_screen 升格 High 后必须拒绝 Always");
    assert_eq!(always_err.code, IpcErrorCode::InvalidInput);

    let deny_ack = runtime
        .resolve_approval(ResolveApprovalInput {
            session_id: ack.session_id.clone(),
            run_id: ack.run_id.clone(),
            tool_use_id: "tu_after_alt".into(),
            decision: ApprovalDecisionDto::Deny,
            reason: Some("拒绝测试".into()),
        })
        .expect("Deny 应成功");
    assert!(deny_ack.resolved);
    stream.wait_finished().await;
    runtime.shutdown_terminals();
}
