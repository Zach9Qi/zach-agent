//! T-091（ADR-0026 第 4 节）真 PTY 终端工具闭环集成测试：
//! 覆盖 `terminal_exec` 持久 `cwd`/后台保活/超时保活/忙碌禁写/跨会话与跨角色隔离/上限 4/ANSI 剥离/脱敏，
//! 以及 `terminal_list`/`terminal_read`/`terminal_read_user`/`terminal_interrupt` 的权限与语义边界。

use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_core::{
    CancelSource, CoreError, SessionAlwaysScope, Tool, ToolCallContext, ToolOutput, ToolProgress,
    ToolResultContent,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use terminal_pty::{
    CommandState, CreateSessionOptions, CwdTrust, MAX_AGENT_TERMINALS_PER_SESSION, PtyManager,
    ResolvedShell, SanitizerConfig, ShellKind, ShellPreference, TerminalRole, resolve_host_shell,
};
use tool_terminal::{
    OutsidePolicy, TERMINAL_TOOL_NAME, TOOL_TERMINAL_INTERRUPT, TOOL_TERMINAL_LIST,
    TOOL_TERMINAL_READ, TOOL_TERMINAL_READ_USER, TerminalConfig, TerminalInterruptTool,
    TerminalListTool, TerminalReadTool, TerminalReadUserTool, TerminalTool,
    builtin_terminal_aux_tools, builtin_terminal_tool_metadata, parse_running_terminal_id,
};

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
        ShellKind::GitBash | ShellKind::Bash | ShellKind::Zsh | ShellKind::Sh => {
            format!("sleep {secs}")
        }
    }
}

fn pwd_cmd(shell: &ResolvedShell) -> &'static str {
    match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => "(Get-Location).ProviderPath",
        ShellKind::GitBash | ShellKind::Bash | ShellKind::Zsh | ShellKind::Sh => "pwd",
    }
}

fn echo_ansi_and_secret_cmd(shell: &ResolvedShell, secret: &str) -> String {
    match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            format!(r#"Write-Output ("$([char]27)[32mCOLOR_OK$([char]27)[0m " + '{secret}')"#)
        }
        ShellKind::GitBash | ShellKind::Bash | ShellKind::Zsh | ShellKind::Sh => {
            format!("printf '\\033[32mCOLOR_OK\\033[0m %s\\n' '{secret}'")
        }
    }
}

fn make_call(session_id: &str, tool_name: &str, arguments: Value) -> ToolCallContext {
    ToolCallContext {
        session_id: session_id.to_owned(),
        step_index: 0,
        tool_use_id: format!("tu_{tool_name}"),
        tool_name: tool_name.to_owned(),
        arguments,
    }
}

fn output_text(out: &ToolOutput) -> String {
    out.content
        .iter()
        .filter_map(|c| match c {
            ToolResultContent::Text(s) => Some(s.as_str()),
            ToolResultContent::Image(_) => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn spawn_user_pty(pty: &PtyManager, session_id: Option<&str>, cwd: &Path) -> String {
    let canonical = workspace_sandbox::canonicalize_workspace_root(&cwd.to_string_lossy())
        .expect("规范化目录失败");
    pty.create_session(CreateSessionOptions {
        session_id: session_id.map(str::to_owned),
        role: TerminalRole::User,
        shell: host_shell(),
        cwd: canonical.into(),
        cols: Some(100),
        rows: Some(30),
        base_env: None,
        sanitizer: SanitizerConfig::default(),
    })
    .expect("创建 User PTY 失败")
    .terminal_id
}

#[test]
fn metadata_and_aux_tools_match_adr_0026_security_semantics() {
    let meta = builtin_terminal_tool_metadata();
    assert_eq!(meta.len(), 5);
    let by_name: std::collections::HashMap<&str, _> = meta.into_iter().collect();

    assert_eq!(
        by_name[TERMINAL_TOOL_NAME].session_always,
        SessionAlwaysScope::CommandPrefix
    );
    assert_eq!(
        by_name[TOOL_TERMINAL_LIST].session_always,
        SessionAlwaysScope::ToolName
    );
    assert_eq!(
        by_name[TOOL_TERMINAL_READ].session_always,
        SessionAlwaysScope::ToolName
    );
    assert_eq!(
        by_name[TOOL_TERMINAL_READ_USER].session_always,
        SessionAlwaysScope::Disabled,
        "terminal_read_user 必须禁止升级为会话始终允许"
    );
    assert_eq!(
        by_name[TOOL_TERMINAL_INTERRUPT].session_always,
        SessionAlwaysScope::ToolName
    );

    let pty = Arc::new(PtyManager::new());
    let aux = builtin_terminal_aux_tools(pty);
    let names: Vec<String> = aux.iter().map(|t| t.definition().name).collect();
    assert_eq!(
        names,
        vec![
            TOOL_TERMINAL_LIST,
            TOOL_TERMINAL_READ,
            TOOL_TERMINAL_READ_USER,
            TOOL_TERMINAL_INTERRUPT,
        ]
    );
    assert!(
        !names.iter().any(|n| n == "terminal_write_input"),
        "Agent 侧绝不得注册自由写键工具 terminal_write_input"
    );
}

#[tokio::test]
async fn terminal_exec_pty_persists_cwd_emits_bound_strips_ansi_and_redacts_secrets() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let sub = temp.path().join("sub_alpha");
    fs::create_dir_all(&sub).expect("创建子目录失败");

    let shell = host_shell();
    let pty = Arc::new(PtyManager::new());
    let cfg = TerminalConfig::new(temp.path(), shell.clone())
        .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate);
    let tool = TerminalTool::with_pty_manager(cfg, Arc::clone(&pty)).expect("构造 TerminalTool");
    let cancel = CancelSource::new();

    // 第 1 步：cd 到工作区子目录，验证 ToolTerminalBound 事件下发。
    let bound_ids: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let bound_clone = Arc::clone(&bound_ids);
    let progress1 = ToolProgress::from_callbacks(
        |_| {},
        move |tid| {
            bound_clone.lock().unwrap().push(tid);
        },
    );
    let out1 = tool
        .execute(
            make_call(
                "sess_persist",
                TERMINAL_TOOL_NAME,
                json!({ "command": "cd sub_alpha" }),
            ),
            cancel.token(),
            progress1,
        )
        .await
        .expect("第 1 步执行失败");
    assert!(
        !out1.is_error,
        "cd sub_alpha 应成功：{}",
        output_text(&out1)
    );
    let tid1 = {
        let list = bound_ids.lock().unwrap();
        assert_eq!(list.len(), 1, "执行前必须精确发出 1 次 ToolTerminalBound");
        list[0].clone()
    };

    // 第 2 步：省略 cwd 与 terminal_id，复用同一 PTY 并验证持久目录、ANSI 剥离与凭据脱敏。
    let secret = "sk-ant-api03-TESTSECRET12345678901234567890";
    let deltas: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let deltas_clone = Arc::clone(&deltas);
    let bound2: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let bound2_clone = Arc::clone(&bound2);
    let progress2 = ToolProgress::from_callbacks(
        move |d| {
            deltas_clone.lock().unwrap().push(d.text);
        },
        move |tid| {
            bound2_clone.lock().unwrap().push(tid);
        },
    );
    let cmd2 = match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            format!(
                "{}; {}",
                pwd_cmd(&shell),
                echo_ansi_and_secret_cmd(&shell, secret)
            )
        }
        _ => format!(
            "{}; {}",
            pwd_cmd(&shell),
            echo_ansi_and_secret_cmd(&shell, secret)
        ),
    };
    let out2 = tool
        .execute(
            make_call(
                "sess_persist",
                TERMINAL_TOOL_NAME,
                json!({ "command": cmd2 }),
            ),
            cancel.token(),
            progress2,
        )
        .await
        .expect("第 2 步执行失败");
    assert!(!out2.is_error, "第 2 步应成功：{}", output_text(&out2));
    assert_eq!(
        bound2.lock().unwrap().as_slice(),
        std::slice::from_ref(&tid1),
        "省略 terminal_id 时应确定性复用同一空闲 Agent PTY"
    );

    let text2 = output_text(&out2);
    assert!(
        text2.contains("sub_alpha"),
        "持久化 PTY 应保持在 sub_alpha：{text2}"
    );
    assert!(text2.contains("COLOR_OK"), "输出应包含纯文本正文：{text2}");
    assert!(
        !text2.contains('\x1b'),
        "发给模型的输出不得残留 ANSI 转义：{text2:?}"
    );
    assert!(
        !text2.contains(secret) && text2.contains("[REDACTED]"),
        "敏感凭据必须 100% 脱敏：{text2}"
    );
    let merged_deltas = deltas.lock().unwrap().join("");
    assert!(
        !merged_deltas.contains('\x1b'),
        "增量 ToolOutputDelta 不得携带原始 ANSI 转义码：{merged_deltas:?}"
    );

    pty.shutdown_all();
}

#[tokio::test]
async fn background_timeout_busy_forbid_auto_allocate_and_interrupt_work_end_to_end() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = host_shell();
    let pty = Arc::new(PtyManager::new());
    let cfg =
        TerminalConfig::new(temp.path(), shell.clone()).with_timeout_bounds(500, 1_500, 30_000);
    let exec_tool = TerminalTool::with_pty_manager(cfg, Arc::clone(&pty)).expect("构造 exec");
    let read_tool = TerminalReadTool::new(Arc::clone(&pty));
    let interrupt_tool = TerminalInterruptTool::new(Arc::clone(&pty));
    let cancel = CancelSource::new();

    // 1. background: true 启动长耗时命令 -> 返回 is_error: false + running: terminal_id=<id>
    let bg_out = exec_tool
        .execute(
            make_call(
                "sess_bg",
                TERMINAL_TOOL_NAME,
                json!({ "command": sleep_cmd(&shell, 20), "background": true }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("background 执行不应返回 CoreError");
    assert!(!bg_out.is_error, "background 启动必须返回 is_error=false");
    let bg_text = output_text(&bg_out);
    let tid1 = parse_running_terminal_id(&bg_text)
        .expect("background 返回首行必须匹配 running: terminal_id=<id>")
        .to_owned();
    assert!(
        matches!(
            pty.get_session_meta(&tid1).unwrap().command_state,
            CommandState::Running { .. }
        ),
        "后台启动后 PTY 必须保持 Running 态"
    );

    // 2. 显式传入忙碌 terminal_id -> 绝对禁写，返回业务错误
    let busy_out = exec_tool
        .execute(
            make_call(
                "sess_bg",
                TERMINAL_TOOL_NAME,
                json!({ "command": "echo forbidden", "terminal_id": tid1 }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("忙碌拒绝应返回 Ok(ToolOutput)");
    assert!(busy_out.is_error, "忙碌 PTY 显式写入必须返回 is_error=true");

    // 3. 省略 terminal_id -> 自动分配第 2 个空闲 Agent PTY 执行
    let auto_out = exec_tool
        .execute(
            make_call(
                "sess_bg",
                TERMINAL_TOOL_NAME,
                json!({ "command": "echo second_pty" }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("自动分配新 PTY 应成功");
    assert!(
        !auto_out.is_error,
        "自动分配应成功：{}",
        output_text(&auto_out)
    );
    assert!(output_text(&auto_out).contains("second_pty"));
    let agent_ids: Vec<String> = pty
        .list_sessions(Some("sess_bg"))
        .into_iter()
        .filter(|m| m.role == TerminalRole::Agent)
        .map(|m| m.terminal_id)
        .collect();
    assert_eq!(
        agent_ids.len(),
        2,
        "忙碌时省略 terminal_id 应分配第二个 Agent PTY"
    );

    // 4. terminal_read 可观测运行中的 Agent PTY
    let read_out = read_tool
        .execute(
            make_call(
                "sess_bg",
                TOOL_TERMINAL_READ,
                json!({ "terminal_id": tid1, "lines": 20 }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("terminal_read 不应失败");
    assert!(
        !read_out.is_error,
        "terminal_read 应成功：{}",
        output_text(&read_out)
    );
    assert!(output_text(&read_out).contains("running"));

    // 5. terminal_interrupt(force=true) 强杀并回收后台终端
    let int_out = interrupt_tool
        .execute(
            make_call(
                "sess_bg",
                TOOL_TERMINAL_INTERRUPT,
                json!({ "terminal_id": tid1, "force": true }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("terminal_interrupt 不应失败");
    assert!(!int_out.is_error);
    assert!(
        pty.get_session_meta(&tid1).is_err(),
        "force=true 中断后应关闭并移除该终端"
    );

    pty.shutdown_all();
}

#[tokio::test]
async fn timeout_keep_alive_and_cancel_work_end_to_end() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = host_shell();
    let pty = Arc::new(PtyManager::new());
    let cfg =
        TerminalConfig::new(temp.path(), shell.clone()).with_timeout_bounds(500, 1_500, 30_000);
    let exec_tool = TerminalTool::with_pty_manager(cfg, Arc::clone(&pty)).expect("构造 exec");
    let cancel = CancelSource::new();

    // 非 background 超时保活：返回 is_error=false 且 running: terminal_id=<id>，不杀进程树
    let to_out = exec_tool
        .execute(
            make_call(
                "sess_to",
                TERMINAL_TOOL_NAME,
                json!({ "command": sleep_cmd(&shell, 15), "timeout_ms": 600 }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("超时保活应返回 Ok(ToolOutput)");
    assert!(
        !to_out.is_error,
        "超时保活必须返回 is_error=false：{}",
        output_text(&to_out)
    );
    let to_tid = parse_running_terminal_id(&output_text(&to_out))
        .expect("超时保活必须返回 running: terminal_id=<id>")
        .to_owned();
    assert!(matches!(
        pty.get_session_meta(&to_tid).unwrap().command_state,
        CommandState::Running { .. }
    ));

    // 取消路径返回 Err(CoreError::Cancelled)
    let cancel2 = CancelSource::new();
    let cancel_trigger = cancel2.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        cancel_trigger.cancel();
    });
    let cancel_res = exec_tool
        .execute(
            make_call(
                "sess_to",
                TERMINAL_TOOL_NAME,
                json!({ "command": sleep_cmd(&shell, 20), "timeout_ms": 15_000 }),
            ),
            cancel2.token(),
            ToolProgress::noop(),
        )
        .await;
    assert_eq!(cancel_res, Err(CoreError::Cancelled));

    pty.shutdown_all();
}

#[tokio::test]
async fn cross_session_and_cross_role_isolation_and_limit_4_are_enforced() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = host_shell();
    let pty = Arc::new(PtyManager::new());
    let cfg = TerminalConfig::new(temp.path(), shell.clone());
    let exec_tool = TerminalTool::with_pty_manager(cfg, Arc::clone(&pty)).expect("构造 exec");
    let list_tool = TerminalListTool::new(Arc::clone(&pty));
    let read_tool = TerminalReadTool::new(Arc::clone(&pty));
    let interrupt_tool = TerminalInterruptTool::new(Arc::clone(&pty));
    let cancel = CancelSource::new();

    let user_a = spawn_user_pty(&pty, Some("sess_a"), temp.path());
    let user_global = spawn_user_pty(&pty, None, temp.path());
    let user_b = spawn_user_pty(&pty, Some("sess_b"), temp.path());

    // 在 sess_b 创建一个 Agent 终端
    let out_b = exec_tool
        .execute(
            make_call(
                "sess_b",
                TERMINAL_TOOL_NAME,
                json!({ "command": "echo from_b" }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .unwrap();
    assert!(!out_b.is_error);
    let agent_b = pty
        .list_sessions(Some("sess_b"))
        .into_iter()
        .find(|m| m.role == TerminalRole::Agent)
        .expect("sess_b 应有 Agent 终端")
        .terminal_id;

    // 在 sess_a 创建 1 个 Agent 终端
    let out_a = exec_tool
        .execute(
            make_call(
                "sess_a",
                TERMINAL_TOOL_NAME,
                json!({ "command": "echo from_a" }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .unwrap();
    assert!(!out_a.is_error);
    let agent_a = pty
        .list_sessions(Some("sess_a"))
        .into_iter()
        .find(|m| m.role == TerminalRole::Agent)
        .expect("sess_a 应有 Agent 终端")
        .terminal_id;

    // 1. terminal_list 仅暴露 sess_a 与全局 User，严禁暴露 sess_b 的 Agent/User
    let list_out = list_tool
        .execute(
            make_call("sess_a", TOOL_TERMINAL_LIST, json!({})),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .unwrap();
    assert!(!list_out.is_error);
    let list_text = output_text(&list_out);
    assert!(list_text.contains(&agent_a));
    assert!(list_text.contains(&user_a));
    assert!(list_text.contains(&user_global));
    assert!(
        !list_text.contains(&agent_b),
        "严禁泄露其他会话 Agent 终端：{list_text}"
    );
    assert!(
        !list_text.contains(&user_b),
        "严禁泄露其他会话 User 终端：{list_text}"
    );

    // 2. terminal_exec 拒绝 User 终端与跨会话 Agent 终端
    for forbidden in [&user_a, &user_global, &user_b, &agent_b] {
        let out = exec_tool
            .execute(
                make_call(
                    "sess_a",
                    TERMINAL_TOOL_NAME,
                    json!({ "command": "echo nope", "terminal_id": forbidden }),
                ),
                cancel.token(),
                ToolProgress::noop(),
            )
            .await
            .unwrap();
        assert!(out.is_error, "terminal_exec 必须拒绝非法目标 `{forbidden}`");
    }

    // 3. terminal_read 仅允许读本会话 Agent，拒绝 User 与他会话 Agent
    for forbidden in [&user_a, &user_global, &user_b, &agent_b] {
        let out = read_tool
            .execute(
                make_call(
                    "sess_a",
                    TOOL_TERMINAL_READ,
                    json!({ "terminal_id": forbidden }),
                ),
                cancel.token(),
                ToolProgress::noop(),
            )
            .await
            .unwrap();
        assert!(out.is_error, "terminal_read 必须拒绝 `{forbidden}`");
    }

    // 4. terminal_interrupt 拒绝 User 与跨会话 Agent
    for forbidden in [&user_a, &user_global, &user_b, &agent_b] {
        let out = interrupt_tool
            .execute(
                make_call(
                    "sess_a",
                    TOOL_TERMINAL_INTERRUPT,
                    json!({ "terminal_id": forbidden, "force": true }),
                ),
                cancel.token(),
                ToolProgress::noop(),
            )
            .await
            .unwrap();
        assert!(out.is_error, "terminal_interrupt 必须拒绝 `{forbidden}`");
    }

    pty.shutdown_all();
}

#[tokio::test]
async fn terminal_read_user_redacts_secrets_and_enforces_isolation() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = host_shell();
    let pty = Arc::new(PtyManager::new());
    let cfg = TerminalConfig::new(temp.path(), shell);
    let exec_tool = TerminalTool::with_pty_manager(cfg, Arc::clone(&pty)).expect("构造 exec");
    let read_user_tool = TerminalReadUserTool::new(Arc::clone(&pty));
    let cancel = CancelSource::new();

    let user_a = spawn_user_pty(&pty, Some("sess_a"), temp.path());
    let user_global = spawn_user_pty(&pty, None, temp.path());
    let user_b = spawn_user_pty(&pty, Some("sess_b"), temp.path());

    let secret = "sk-ant-api03-USERTERMINALSECRET999999999999";
    pty.write_input(&user_a, format!("echo {secret}\r").as_bytes())
        .expect("写入用户终端失败");
    tokio::time::sleep(Duration::from_millis(400)).await;

    let out_a = exec_tool
        .execute(
            make_call(
                "sess_a",
                TERMINAL_TOOL_NAME,
                json!({ "command": "echo from_a" }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .unwrap();
    assert!(!out_a.is_error);
    let agent_a = pty
        .list_sessions(Some("sess_a"))
        .into_iter()
        .find(|m| m.role == TerminalRole::Agent)
        .expect("sess_a 应有 Agent 终端")
        .terminal_id;

    let ru_a = read_user_tool
        .execute(
            make_call(
                "sess_a",
                TOOL_TERMINAL_READ_USER,
                json!({ "terminal_id": user_a, "lines": 80 }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .unwrap();
    assert!(
        !ru_a.is_error,
        "应允许读取本会话 User 终端：{}",
        output_text(&ru_a)
    );
    assert!(
        !output_text(&ru_a).contains(secret),
        "User 终端读取输出不得泄露密钥"
    );

    let ru_g = read_user_tool
        .execute(
            make_call(
                "sess_a",
                TOOL_TERMINAL_READ_USER,
                json!({ "terminal_id": user_global }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .unwrap();
    assert!(!ru_g.is_error, "应允许读取全局 User 终端");

    for forbidden in [&agent_a, &user_b] {
        let out = read_user_tool
            .execute(
                make_call(
                    "sess_a",
                    TOOL_TERMINAL_READ_USER,
                    json!({ "terminal_id": forbidden }),
                ),
                cancel.token(),
                ToolProgress::noop(),
            )
            .await
            .unwrap();
        assert!(out.is_error, "terminal_read_user 必须拒绝 `{forbidden}`");
    }

    pty.shutdown_all();
}

#[tokio::test]
async fn per_session_agent_pty_limit_4_is_enforced() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = host_shell();
    let pty = Arc::new(PtyManager::new());
    let cfg = TerminalConfig::new(temp.path(), shell.clone());
    let exec_tool = TerminalTool::with_pty_manager(cfg, Arc::clone(&pty)).expect("构造 exec");
    let cancel = CancelSource::new();

    for _ in 0..MAX_AGENT_TERMINALS_PER_SESSION {
        let out = exec_tool
            .execute(
                make_call(
                    "sess_cap",
                    TERMINAL_TOOL_NAME,
                    json!({ "command": sleep_cmd(&shell, 20), "background": true }),
                ),
                cancel.token(),
                ToolProgress::noop(),
            )
            .await
            .unwrap();
        assert!(!out.is_error, "上限内分配应成功：{}", output_text(&out));
    }
    let over_cap = exec_tool
        .execute(
            make_call(
                "sess_cap",
                TERMINAL_TOOL_NAME,
                json!({ "command": "echo overflow" }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .unwrap();
    assert!(
        over_cap.is_error,
        "超过单会话 4 个 Agent PTY 上限时必须返回 is_error=true"
    );

    pty.shutdown_all();
}

#[tokio::test]
async fn terminal_interrupt_soft_ctrl_c_keeps_pty_alive_and_recovers_idle() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = host_shell();
    let pty = Arc::new(PtyManager::new());
    let cfg = TerminalConfig::new(temp.path(), shell.clone());
    let exec_tool = TerminalTool::with_pty_manager(cfg, Arc::clone(&pty)).expect("构造 exec");
    let interrupt_tool = TerminalInterruptTool::new(Arc::clone(&pty));
    let cancel = CancelSource::new();

    let bg = exec_tool
        .execute(
            make_call(
                "sess_soft_int",
                TERMINAL_TOOL_NAME,
                json!({ "command": sleep_cmd(&shell, 30), "background": true }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("background 启动不应失败");
    assert!(!bg.is_error, "background 启动应成功：{}", output_text(&bg));
    let tid = parse_running_terminal_id(&output_text(&bg))
        .expect("应返回 running: terminal_id=<id>")
        .to_owned();

    // force: false 软中断仅发 Ctrl+C，不销毁终端，且会话应干净回到 Idle
    let int_out = interrupt_tool
        .execute(
            make_call(
                "sess_soft_int",
                TOOL_TERMINAL_INTERRUPT,
                json!({ "terminal_id": tid, "force": false }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("软中断不应失败");
    assert!(!int_out.is_error, "软中断应成功：{}", output_text(&int_out));

    let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    loop {
        let meta = pty
            .get_session_meta(&tid)
            .expect("force=false 软中断后终端必须保持存活");
        if matches!(meta.command_state, CommandState::Idle) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "等待软中断恢复 Idle 超时，当前状态={:?}",
            meta.command_state
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 回到 Idle 后仍可在同一终端继续执行命令
    let follow = exec_tool
        .execute(
            make_call(
                "sess_soft_int",
                TERMINAL_TOOL_NAME,
                json!({ "command": "echo AFTER_CTRL_C", "terminal_id": tid }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("后续命令不应失败");
    assert!(!follow.is_error, "后续命令应成功：{}", output_text(&follow));
    assert!(output_text(&follow).contains("AFTER_CTRL_C"));

    pty.shutdown_all();
}

#[tokio::test]
async fn dropping_terminal_exec_future_cancels_running_pty_to_idle() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = host_shell();
    let pty = Arc::new(PtyManager::new());
    let cfg = TerminalConfig::new(temp.path(), shell.clone());
    let exec_tool = Arc::new(TerminalTool::with_pty_manager(cfg, Arc::clone(&pty)).unwrap());
    let cancel = CancelSource::new();

    let bound_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let bound_slot = Arc::clone(&bound_id);
    let progress = ToolProgress::from_callbacks(
        |_| {},
        move |tid| {
            *bound_slot.lock().unwrap() = Some(tid);
        },
    );

    // 模拟 AgentRuntime `ToolDrive::abort()`：不轮询 cancel 分支而是直接 abort/drop 正在等待的 Future
    let tool_clone = Arc::clone(&exec_tool);
    let token = cancel.token();
    let cmd = sleep_cmd(&shell, 25);
    let handle = tokio::spawn(async move {
        tool_clone
            .execute(
                make_call(
                    "sess_drop",
                    TERMINAL_TOOL_NAME,
                    json!({ "command": cmd, "timeout_ms": 20_000 }),
                ),
                token,
                progress,
            )
            .await
    });

    let wait_bound_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let tid = loop {
        if let Some(id) = bound_id.lock().unwrap().clone()
            && matches!(
                pty.get_session_meta(&id).map(|m| m.command_state),
                Ok(CommandState::Running { .. })
            )
        {
            break id;
        }
        assert!(
            tokio::time::Instant::now() < wait_bound_deadline,
            "等待命令进入 Running 超时"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };

    handle.abort();
    let _ = handle.await;

    let idle_deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    loop {
        let meta = pty.get_session_meta(&tid).expect("终端应保持存活");
        if matches!(meta.command_state, CommandState::Idle) {
            break;
        }
        assert!(
            tokio::time::Instant::now() < idle_deadline,
            "Future 被直接 Drop 后，RAII 取消守卫必须驱动 PTY 回到 Idle，当前状态={:?}",
            meta.command_state
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    pty.shutdown_all();
}

#[tokio::test]
async fn untrusted_cwd_forces_reset_back_to_workspace_root_on_omitted_cwd() {
    let temp = TempDir::new().expect("创建临时目录失败");
    let ws = temp.path().join("ws_untrusted");
    let sub = ws.join("nested_sub");
    fs::create_dir_all(&sub).expect("创建子目录失败");

    let shell = host_shell();
    let pty = Arc::new(PtyManager::new());
    let cfg = TerminalConfig::new(&ws, shell.clone())
        .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate);
    let exec_tool = TerminalTool::with_pty_manager(cfg, Arc::clone(&pty)).expect("构造 exec");
    let cancel = CancelSource::new();

    // 1. 先切到 nested_sub 并输出 \x1b[?1049h 进入备用屏幕，触发 cwd_trust == Untrusted
    let enter_alt = match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            r#"Set-Location nested_sub; [Console]::Write("$([char]27)[?1049h")"#
        }
        _ => "cd nested_sub && printf '\\033[?1049h'",
    };
    let out1 = exec_tool
        .execute(
            make_call(
                "sess_untrusted",
                TERMINAL_TOOL_NAME,
                json!({ "command": enter_alt }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("进入 alt screen 命令不应失败");
    assert!(!out1.is_error, "步骤 1 应成功：{}", output_text(&out1));

    let meta = pty
        .find_idle_agent_session("sess_untrusted", Some(shell.kind))
        .expect("应存在空闲 Agent PTY");
    assert!(
        meta.alternate_screen && meta.cwd_trust == CwdTrust::Untrusted,
        "进入备用屏幕后应为 alternate_screen=true 且 cwd_trust=Untrusted，实际 meta={meta:?}"
    );

    // 2. 省略 cwd 再次执行：必须强制重置回 workspace_root（ws_untrusted），绝不残留在 nested_sub
    let exit_alt_and_pwd = match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            r#"[Console]::Write("$([char]27)[?1049l"); (Get-Location).ProviderPath"#
        }
        _ => "printf '\\033[?1049l'; pwd",
    };
    let out2 = exec_tool
        .execute(
            make_call(
                "sess_untrusted",
                TERMINAL_TOOL_NAME,
                json!({ "command": exit_alt_and_pwd }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("重置目录执行不应失败");
    let text2 = output_text(&out2);
    assert!(!out2.is_error, "重置目录执行应成功：{text2}");
    assert!(
        text2.contains("ws_untrusted") && !text2.contains("nested_sub"),
        "CwdTrust::Untrusted 省略 cwd 必须强制重置回工作区根 ws_untrusted，实际：{text2}"
    );

    pty.shutdown_all();
}
