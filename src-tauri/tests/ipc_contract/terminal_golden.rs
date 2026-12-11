//! ADR-0026 / T-093 单一真 PTY 引擎与全局用户终端双端黄金 DTO 契约测试。

use agent_core::{AgentEvent, ToolOutput, ToolResultContent};
use agent_runtime::{
    ChatStreamEnvelope, TerminalAttachInput, TerminalCloseInput, TerminalCommandStateDto,
    TerminalCreateInput, TerminalCwdTrustDto, TerminalRegistryEventDto, TerminalResizeInput,
    TerminalSessionDto, TerminalShellKindDto, TerminalSnapshotDto, TerminalStreamEventDto,
    TerminalWriteInput, project_agent_event,
};
use serde_json::json;

use super::support::{assert_no_json_null, golden_fixture, sorted_keys};

#[test]
fn pty_terminal_inputs_enforce_camel_case_deny_unknown_fields_and_redacted_debug() {
    let golden = golden_fixture();

    // 1. 5 项入参 DTO 严格 camelCase + deny_unknown_fields（禁止前端传 role、sessionId 或未知字段）。
    let create_in: TerminalCreateInput =
        serde_json::from_value(golden["terminalCreateInput"].clone())
            .expect("黄金 TerminalCreateInput 应反序列化成功");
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
        json!({ "sessionId": "s1" }),
        json!({ "session_id": "s1" }),
        json!({ "cwd": "/repo", "extra": true }),
    ] {
        assert!(
            serde_json::from_value::<TerminalCreateInput>(rejected_create.clone()).is_err(),
            "TerminalCreateInput 必须拒绝 role、sessionId、snake_case 或未知字段：{rejected_create}"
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
}

#[test]
fn pty_terminal_dtos_events_and_display_text_align_with_shared_golden_fixture() {
    let golden = golden_fixture();

    // 2. 全局用户 TerminalSessionDto 三态（Idle / Running / Exited）零 null 精确对齐，不含 role 与 sessionId。
    let idle_session = TerminalSessionDto {
        terminal_id: "term_1".into(),
        shell_kind: TerminalShellKindDto::Zsh,
        cwd: "/Users/dev".into(),
        cwd_trust: TerminalCwdTrustDto::Verified,
        cols: 100,
        rows: 30,
        command_state: TerminalCommandStateDto::Idle,
        alternate_screen: false,
        awaiting_input: false,
    };
    let idle_val = serde_json::to_value(&idle_session).unwrap();
    assert_eq!(idle_val, golden["terminalSessionUser"]);
    assert_no_json_null(&idle_val, "terminalSessionUser");
    assert!(idle_val.get("sessionId").is_none());
    assert!(idle_val.get("role").is_none());

    let running_session = TerminalSessionDto {
        terminal_id: "term_2".into(),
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
    let running_val = serde_json::to_value(&running_session).unwrap();
    assert_eq!(running_val, golden["terminalSessionRunning"]);
    assert_no_json_null(&running_val, "terminalSessionRunning");

    let exited_session = TerminalSessionDto {
        terminal_id: "term_3".into(),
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
            session: idle_session,
        },
        TerminalRegistryEventDto::Updated {
            session: running_session,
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

    // 4. ToolCallFinished 携带安全 SGR `displayText` 且自动脱敏跨 SGR 拆分凭据的黄金契约。
    let styled_finished = project_agent_event(&AgentEvent::ToolCallFinished {
        session_id: "s1".into(),
        step_index: 0,
        tool_use_id: "tu-term-1".into(),
        tool_name: "terminal_exec".into(),
        output: ToolOutput {
            content: vec![ToolResultContent::Text(
                "exit_code: 0\nstdout:\nok\ntoken=sk-ant-api03-SECRET1234567890".into(),
            )],
            is_error: false,
            display_text: Some(
                "\x1b[32mok\x1b[0m\ntoken=\x1b[31msk-ant-\x1b[0mapi03-SECRET1234567890".into(),
            ),
        },
        duration_ms: 85,
    })
    .expect("ToolCallFinished 必须投影");
    let styled_env = ChatStreamEnvelope {
        session_id: "s1".into(),
        run_id: "r1".into(),
        seq: 7,
        event: styled_finished,
    };
    let styled_val = serde_json::to_value(&styled_env).unwrap();
    assert_eq!(styled_val, golden["toolCallFinishedWithDisplayText"]);
    assert_no_json_null(&styled_val, "toolCallFinishedWithDisplayText");
}
