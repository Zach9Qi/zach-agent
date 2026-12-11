//! ADR-0026 / T-089 内置真 PTY 终端双端黄金 DTO、`ToolTerminalBound` 与运行态文本头契约测试。

use agent_core::AgentEvent;
use agent_runtime::{
    ChatStreamEnvelope, TerminalAttachInput, TerminalCloseInput, TerminalCommandStateDto,
    TerminalCreateInput, TerminalCwdTrustDto, TerminalListInput, TerminalRegistryEventDto,
    TerminalResizeInput, TerminalRoleDto, TerminalSessionDto, TerminalShellKindDto,
    TerminalSnapshotDto, TerminalStreamEventDto, TerminalWriteInput, project_agent_event,
};
use serde_json::{Value, json};
use tool_terminal::{format_running_terminal_output, parse_running_terminal_id};

use super::support::{assert_no_json_null, golden_fixture, sorted_keys};

#[test]
fn pty_terminal_inputs_enforce_camel_case_deny_unknown_fields_and_redacted_debug() {
    let golden = golden_fixture();

    // 1. 6 项入参 DTO 严格 camelCase + deny_unknown_fields（特别禁止前端传 role 伪造 Agent 终端）。
    let create_in: TerminalCreateInput =
        serde_json::from_value(golden["terminalCreateInput"].clone())
            .expect("黄金 TerminalCreateInput 应反序列化成功");
    assert_eq!(create_in.session_id.as_deref(), Some("sess-golden-1"));
    assert_eq!(create_in.cwd.as_deref(), Some("/repo/app"));
    assert_eq!(create_in.cols, Some(120));
    assert_eq!(create_in.rows, Some(36));

    let create_min: TerminalCreateInput =
        serde_json::from_value(golden["terminalCreateInputMinimal"].clone())
            .expect("空对象 TerminalCreateInput 应反序列化成功");
    assert_eq!(create_min, TerminalCreateInput::default());

    for rejected_create in [
        json!({ "role": "agent" }),
        json!({ "role": "user" }),
        json!({ "session_id": "s1" }),
        json!({ "cwd": "/repo", "extra": true }),
    ] {
        assert!(
            serde_json::from_value::<TerminalCreateInput>(rejected_create.clone()).is_err(),
            "TerminalCreateInput 必须拒绝 role、snake_case 或未知字段：{rejected_create}"
        );
    }

    let attach_in: TerminalAttachInput =
        serde_json::from_value(golden["terminalAttachInput"].clone()).unwrap();
    assert_eq!(attach_in.terminal_id, "term_1");
    assert!(
        serde_json::from_value::<TerminalAttachInput>(json!({ "terminal_id": "term_1" })).is_err()
    );

    let write_in: TerminalWriteInput =
        serde_json::from_value(golden["terminalWriteInput"].clone()).unwrap();
    assert_eq!(write_in.terminal_id, "term_1");
    assert_eq!(write_in.data, "ls -la\r");
    // 人类击键可能含密码，Debug 输出必须完全擦除明文 data。
    let secret_write = TerminalWriteInput {
        terminal_id: "term_1".into(),
        data: "sudo-hunter2-secret-pass\r".into(),
    };
    let debug_text = format!("{secret_write:?}");
    assert!(
        !debug_text.contains("sudo-hunter2-secret-pass"),
        "TerminalWriteInput Debug 严禁泄露明文击键：{debug_text}"
    );
    assert!(debug_text.contains("[REDACTED]"));
    assert!(
        serde_json::from_value::<TerminalWriteInput>(
            json!({ "terminalId": "term_1", "data": "x", "extra": 1 })
        )
        .is_err()
    );

    let resize_in: TerminalResizeInput =
        serde_json::from_value(golden["terminalResizeInput"].clone()).unwrap();
    assert_eq!((resize_in.cols, resize_in.rows), (120, 40));
    assert!(
        serde_json::from_value::<TerminalResizeInput>(
            json!({ "terminalId": "term_1", "cols": 80, "rows": 24, "extra": true })
        )
        .is_err()
    );

    let close_in: TerminalCloseInput =
        serde_json::from_value(golden["terminalCloseInput"].clone()).unwrap();
    assert_eq!(close_in.terminal_id, "term_1");
    assert!(
        serde_json::from_value::<TerminalCloseInput>(json!({ "terminal_id": "term_1" })).is_err()
    );

    let list_in: TerminalListInput =
        serde_json::from_value(golden["terminalListInput"].clone()).unwrap();
    assert_eq!(list_in.session_id.as_deref(), Some("sess-golden-1"));
    let list_all: TerminalListInput =
        serde_json::from_value(golden["terminalListInputAll"].clone()).unwrap();
    assert_eq!(list_all.session_id, None);
    assert!(serde_json::from_value::<TerminalListInput>(json!({ "session_id": "s1" })).is_err());
}

#[test]
fn pty_terminal_dtos_events_and_running_header_align_with_shared_golden_fixture() {
    let golden = golden_fixture();

    // 2. TerminalSessionDto 三态（全局 User Idle / 会话 Agent Running / Exited）零 null 精确对齐。
    let user_session = TerminalSessionDto {
        terminal_id: "term_1".into(),
        session_id: None,
        role: TerminalRoleDto::User,
        shell_kind: TerminalShellKindDto::Zsh,
        cwd: "/Users/dev".into(),
        cwd_trust: TerminalCwdTrustDto::Verified,
        cols: 100,
        rows: 30,
        command_state: TerminalCommandStateDto::Idle,
        alternate_screen: false,
        awaiting_input: false,
    };
    let user_val = serde_json::to_value(&user_session).unwrap();
    assert_eq!(user_val, golden["terminalSessionUser"]);
    assert_no_json_null(&user_val, "terminalSessionUser");
    assert!(user_val.get("sessionId").is_none());

    let agent_running = TerminalSessionDto {
        terminal_id: "term_2".into(),
        session_id: Some("sess-golden-1".into()),
        role: TerminalRoleDto::Agent,
        shell_kind: TerminalShellKindDto::Pwsh,
        cwd: "/repo/app".into(),
        cwd_trust: TerminalCwdTrustDto::Untrusted,
        cols: 120,
        rows: 36,
        command_state: TerminalCommandStateDto::Running {
            command_id: "cmd_abc123def456".into(),
            started_at_ms: 1_733_100_020_000,
        },
        alternate_screen: true,
        awaiting_input: true,
    };
    let agent_val = serde_json::to_value(&agent_running).unwrap();
    assert_eq!(agent_val, golden["terminalSessionAgentRunning"]);
    assert_no_json_null(&agent_val, "terminalSessionAgentRunning");

    let exited_session = TerminalSessionDto {
        terminal_id: "term_3".into(),
        session_id: Some("sess-golden-1".into()),
        role: TerminalRoleDto::Agent,
        shell_kind: TerminalShellKindDto::Bash,
        cwd: "/repo/app".into(),
        cwd_trust: TerminalCwdTrustDto::Verified,
        cols: 100,
        rows: 30,
        command_state: TerminalCommandStateDto::Exited { exit_code: 130 },
        alternate_screen: false,
        awaiting_input: false,
    };
    assert_eq!(
        serde_json::to_value(&exited_session).unwrap(),
        golden["terminalSessionExited"]
    );

    // 3. TerminalSnapshotDto 与 TerminalStreamEventDto / TerminalRegistryEventDto 黄金对齐。
    let snapshot = TerminalSnapshotDto {
        terminal_id: "term_1".into(),
        seq: 4,
        cols: 100,
        rows: 30,
        replay_ansi: "\u{001b}[32m➜ app \u{001b}[0m".into(),
    };
    let snap_val = serde_json::to_value(&snapshot).unwrap();
    assert_eq!(
        sorted_keys(&snap_val),
        ["cols", "replayAnsi", "rows", "seq", "terminalId"]
    );
    assert_eq!(snap_val, golden["terminalSnapshot"]);

    let stream_events = vec![
        TerminalStreamEventDto::Data {
            seq: 5,
            data: "hello\r\n".into(),
        },
        TerminalStreamEventDto::Exited {
            seq: 6,
            exit_code: 0,
        },
    ];
    assert_eq!(
        serde_json::to_value(&stream_events).unwrap(),
        golden["terminalStreamEvents"]
    );

    let registry_events = vec![
        TerminalRegistryEventDto::Created {
            session: user_session,
        },
        TerminalRegistryEventDto::Updated {
            session: agent_running,
        },
        TerminalRegistryEventDto::Exited {
            terminal_id: "term_2".into(),
            exit_code: 0,
        },
        TerminalRegistryEventDto::Closed {
            terminal_id: "term_1".into(),
        },
    ];
    let reg_val = serde_json::to_value(&registry_events).unwrap();
    assert_eq!(reg_val, golden["terminalRegistryEvents"]);
    assert_no_json_null(&reg_val, "terminalRegistryEvents");

    // 4. AgentEvent::ToolTerminalBound -> ChatStreamEvent::ToolTerminalBound 黄金对齐。
    let bound_projected = project_agent_event(&AgentEvent::ToolTerminalBound {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-1".into(),
        terminal_id: "term_2".into(),
    })
    .expect("ToolTerminalBound 必须投影");
    let bound_env = ChatStreamEnvelope {
        session_id: "s1".into(),
        run_id: "r1".into(),
        seq: 6,
        event: bound_projected,
    };
    let bound_val = serde_json::to_value(&bound_env).unwrap();
    assert_eq!(bound_val, golden["toolTerminalBoundEvent"]);
    assert_no_json_null(&bound_val, "toolTerminalBoundEvent");

    // 5. terminal_exec 运行态文本头黄金契约。
    let running_text =
        format_running_terminal_output("term_2", "Server listening on http://127.0.0.1:3000");
    assert_eq!(
        Value::String(running_text.clone()),
        golden["terminalExecRunningOutput"]
    );
    assert_eq!(parse_running_terminal_id(&running_text), Some("term_2"));

    let running_empty = format_running_terminal_output("term_2", "");
    assert_eq!(
        Value::String(running_empty.clone()),
        golden["terminalExecRunningOutputEmpty"]
    );
    assert_eq!(parse_running_terminal_id(&running_empty), Some("term_2"));
}
