//! T-093（ADR-0026 第 3–4 节）单一真 PTY 引擎与全局用户终端按需只读工具集成测试：
//! 覆盖 `terminal_exec` 一次性真 PTY 执行、纯文本/安全 SGR 双轨输出与脱敏、流式 SGR 增量、
//! 拒绝已移除参数（`terminal_id`/`background`）、不污染 `PtyManager` 用户终端列表，
//! 以及 `terminal_list`/`terminal_read` 全局按需观测用户终端并全量脱敏的完整闭环。

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agent_core::{
    CancelSource, SessionAlwaysScope, Tool, ToolCallContext, ToolOutput, ToolProgress,
    ToolResultContent,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use terminal_pty::{
    CreateSessionOptions, PtyManager, ResolvedShell, SanitizerConfig, ShellKind, ShellPreference,
    resolve_host_shell,
};
use tool_terminal::{
    OutsidePolicy, TERMINAL_TOOL_NAME, TOOL_TERMINAL_LIST, TOOL_TERMINAL_READ, TerminalConfig,
    TerminalListTool, TerminalReadTool, TerminalTool, builtin_terminal_aux_tools,
    builtin_terminal_tool_metadata,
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

fn echo_ansi_and_secret_cmd(shell: &ResolvedShell, secret: &str) -> String {
    match shell.kind {
        ShellKind::Pwsh | ShellKind::WindowsPowerShell => {
            format!(
                r#"Write-Output ("$([char]27)[32mCOLOR_OK$([char]27)[0m"); Write-Output ("token=" + "$([char]27)[31m" + '{p1}' + "$([char]27)[0m" + '{p2}')"#,
                p1 = &secret[..12],
                p2 = &secret[12..],
            )
        }
        ShellKind::GitBash | ShellKind::Bash | ShellKind::Zsh | ShellKind::Sh => {
            format!(
                "printf '\\033[32mCOLOR_OK\\033[0m\\ntoken=\\033[31m%s\\033[0m%s\\n' '{}' '{}'",
                &secret[..12],
                &secret[12..],
            )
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

fn spawn_user_pty(pty: &PtyManager, cwd: &Path) -> String {
    let canonical = workspace_sandbox::canonicalize_workspace_root(&cwd.to_string_lossy())
        .expect("规范化目录失败");
    pty.create_session(CreateSessionOptions {
        shell: host_shell(),
        cwd: canonical.into(),
        cols: Some(100),
        rows: Some(30),
        base_env: None,
        sanitizer: SanitizerConfig::default(),
    })
    .expect("创建用户 PTY 失败")
    .terminal_id
}

#[test]
fn metadata_and_aux_tools_match_adr_0026_single_engine_semantics() {
    let meta = builtin_terminal_tool_metadata();
    assert_eq!(meta.len(), 3);
    let by_name: HashMap<&str, _> = meta.into_iter().collect();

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

    let pty = Arc::new(PtyManager::new());
    let aux = builtin_terminal_aux_tools(pty);
    let names: Vec<String> = aux.iter().map(|t| t.definition().name).collect();
    assert_eq!(names, vec![TOOL_TERMINAL_LIST, TOOL_TERMINAL_READ]);
    for forbidden in [
        "terminal_write_input",
        "terminal_read_user",
        "terminal_interrupt",
    ] {
        assert!(
            !names.iter().any(|n| n == forbidden),
            "Agent 侧绝不得注册已移除或越权工具 {forbidden}"
        );
    }
}

#[tokio::test]
async fn terminal_exec_ephemeral_pty_emits_dual_outputs_redacts_split_secrets_and_leaves_zero_user_tabs()
 {
    let temp = TempDir::new().expect("创建临时目录失败");
    let shell = host_shell();
    let pty = Arc::new(PtyManager::new());
    let cfg = TerminalConfig::new(temp.path(), shell.clone())
        .with_outside_workspace(OutsidePolicy::AllowViaApprovalGate);
    let tool = TerminalTool::new(cfg).expect("构造 TerminalTool");
    let cancel = CancelSource::new();

    // 1. 拒绝已移除的 terminal_id 与 background 参数
    for legacy_args in [
        json!({ "command": "echo hi", "terminal_id": "term_1" }),
        json!({ "command": "echo hi", "background": true }),
    ] {
        let rejected = tool
            .execute(
                make_call("sess_a", TERMINAL_TOOL_NAME, legacy_args),
                cancel.token(),
                ToolProgress::noop(),
            )
            .await
            .expect("参数拒绝应返回 ToolOutput");
        assert!(rejected.is_error);
    }

    // 2. 执行带 ANSI 颜色与跨 SGR 拆分敏感凭据的命令
    let secret = "sk-ant-api03-TESTSECRET12345678901234567890";
    let deltas: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let deltas_clone = Arc::clone(&deltas);
    let progress = ToolProgress::from_fn(move |d| {
        deltas_clone.lock().unwrap().push(d.text);
    });
    let out = tool
        .execute(
            make_call(
                "sess_a",
                TERMINAL_TOOL_NAME,
                json!({ "command": echo_ansi_and_secret_cmd(&shell, secret) }),
            ),
            cancel.token(),
            progress,
        )
        .await
        .expect("执行失败");
    assert!(!out.is_error, "应执行成功：{}", output_text(&out));

    // 发给模型的 content：纯文本、无 ANSI、100% 脱敏
    let plain = output_text(&out);
    assert!(plain.contains("exit_code: 0"), "{plain}");
    assert!(plain.contains("COLOR_OK"), "{plain}");
    assert!(!plain.contains('\x1b'), "纯文本不得含 ANSI：{plain:?}");
    assert!(
        !plain.contains("TESTSECRET") && plain.contains("[REDACTED]"),
        "纯文本必须脱敏：{plain:?}"
    );

    // 供 UI 与 Trace 落盘的 display_text：保留安全行 SGR，脱敏并退回命中凭据行
    let display = out
        .display_text
        .as_deref()
        .expect("有输出时必须填充 display_text");
    assert!(
        (display.contains("\x1b[32m") || display.contains("\x1b[0;32m"))
            && display.contains("COLOR_OK"),
        "安全行应保留 SGR 绿色：{display:?}"
    );
    assert!(
        !display.contains("TESTSECRET") && display.contains("[REDACTED]"),
        "display_text 中跨 SGR 拆分的凭据也必须脱敏：{display:?}"
    );

    // 实时流增量包含 COLOR_OK
    let merged_deltas = deltas.lock().unwrap().join("");
    assert!(
        merged_deltas.contains("COLOR_OK"),
        "实时增量应包含输出：{merged_deltas:?}"
    );

    // 关键约束：Agent 一次性 PTY 绝不污染全局用户终端管理器
    assert!(
        pty.list_sessions().is_empty(),
        "Agent 命令执行后用户终端列表必须保持纯净"
    );
}

#[tokio::test]
async fn terminal_list_and_terminal_read_observe_all_global_user_terminals_across_sessions_with_redaction()
 {
    let temp = TempDir::new().expect("创建临时目录失败");
    let pty = Arc::new(PtyManager::new());
    let list_tool = TerminalListTool::new(Arc::clone(&pty));
    let read_tool = TerminalReadTool::new(Arc::clone(&pty));
    let cancel = CancelSource::new();

    // 人类打开 2 个全局终端
    let user_tid_1 = spawn_user_pty(&pty, temp.path());
    let user_tid_2 = spawn_user_pty(&pty, temp.path());

    // 在终端 1 中输入含凭据的回显命令
    let secret = "ghp_0123456789abcdefghijklmnopqrstuvwxyzABCD";
    pty.write_input(
        &user_tid_1,
        format!("echo USER_GLOBAL_READY {secret}\r").as_bytes(),
    )
    .expect("向用户终端写入命令失败");

    // 轮询等待用户终端屏幕出现预期文本
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let snap = pty
            .read_plain_text(&user_tid_1, Some(80))
            .unwrap_or_default();
        if snap.contains("USER_GLOBAL_READY") {
            break;
        }
        assert!(Instant::now() < deadline, "等待用户终端输出超时: {snap:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // 任意不同对话会话（sess_alpha / sess_beta）均可全局列出并按需读取所有用户终端
    for sid in ["sess_alpha", "sess_beta"] {
        let listed = list_tool
            .execute(
                make_call(sid, TOOL_TERMINAL_LIST, json!({})),
                cancel.token(),
                ToolProgress::noop(),
            )
            .await
            .expect("terminal_list 不应失败");
        assert!(!listed.is_error);
        let parsed: Value =
            serde_json::from_str(&output_text(&listed)).expect("terminal_list 输出应为合法 JSON");
        let ids: Vec<&str> = parsed["terminals"]
            .as_array()
            .expect("terminals 应为数组")
            .iter()
            .filter_map(|v| v["terminal_id"].as_str())
            .collect();
        assert!(
            ids.contains(&user_tid_1.as_str()) && ids.contains(&user_tid_2.as_str()),
            "会话 {sid} 必须可见全部用户终端，实际：{ids:?}"
        );

        let read = read_tool
            .execute(
                make_call(
                    sid,
                    TOOL_TERMINAL_READ,
                    json!({ "terminal_id": user_tid_1, "lines": 50 }),
                ),
                cancel.token(),
                ToolProgress::noop(),
            )
            .await
            .expect("terminal_read 不应失败");
        assert!(!read.is_error, "{}", output_text(&read));
        let body = output_text(&read);
        assert!(body.contains("USER_GLOBAL_READY"), "{body}");
        assert!(
            !body.contains(secret) && body.contains("[REDACTED]"),
            "用户终端读取结果必须 100% 脱敏：{body}"
        );
        assert!(!body.contains('\x1b'), "发给模型的读屏纯文本不得含 ANSI");
    }

    // 读取不存在的 terminal_id 返回清晰业务错误
    let missing = read_tool
        .execute(
            make_call(
                "sess_alpha",
                TOOL_TERMINAL_READ,
                json!({ "terminal_id": "term_not_exists" }),
            ),
            cancel.token(),
            ToolProgress::noop(),
        )
        .await
        .expect("不存在的终端应返回 ToolOutput");
    assert!(missing.is_error);

    pty.shutdown_all();
}
