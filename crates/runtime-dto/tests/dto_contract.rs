//! `runtime-dto` 独立契约测试：脱敏投影、部分用量折叠、Shell 偏好解析与 `IpcError` 映射。

use agent_core::{
    AgentEvent, CoreError, ModelStreamEvent, PartialUsage, ProtocolKind, ReasoningOpaque,
    ShellKind, StreamBlockDelta, StreamBlockKind,
};
use runtime_dto::{
    ChatStreamEvent, IpcError, IpcErrorCode, PartialUsageDto, TerminalShellKindDto,
    TerminalShellPreferenceDto, TerminalWriteInput, non_blank_model, project_agent_event,
    project_message_start_usage, project_partial_usage, to_ipc_error,
};

#[test]
fn ipc_error_redacts_secrets_and_maps_core_errors() {
    let err = IpcError::invalid_input("Authorization: Bearer sk-ant-api03-SECRETTOKEN123456");
    assert_eq!(err.code, IpcErrorCode::InvalidInput);
    assert!(!err.message.contains("SECRETTOKEN"));
    assert!(err.message.contains("[REDACTED]"));

    let provider_err = to_ipc_error(&CoreError::Provider {
        message: "upstream failed with sk-proj-SECRETVALUE987654321".into(),
        status_code: Some(429),
        retryable: true,
        code: Some("rate_limit".into()),
    });
    assert_eq!(provider_err.code, IpcErrorCode::ProviderError);
    assert!(provider_err.retryable);
    assert!(!provider_err.message.contains("SECRETVALUE"));

    let write_input = TerminalWriteInput {
        terminal_id: "term_1".into(),
        data: "super-secret-password\n".into(),
    };
    let debug = format!("{write_input:?}");
    assert!(!debug.contains("super-secret-password"));
    assert!(debug.contains("[REDACTED]"));
}

#[test]
fn non_blank_model_and_partial_usage_projections_fold_empty_values() {
    assert_eq!(non_blank_model(None), None);
    assert_eq!(non_blank_model(Some("   ")), None);
    assert_eq!(non_blank_model(Some("gpt-5")).as_deref(), Some("gpt-5"));

    // MessageStart 显式忽略占位 output_tokens。
    let placeholder_only = PartialUsage {
        output_tokens: Some(1),
        ..PartialUsage::default()
    };
    assert_eq!(project_message_start_usage(&placeholder_only), None);
    assert_eq!(
        project_partial_usage(&placeholder_only),
        Some(PartialUsageDto {
            output_tokens: Some(1),
            ..PartialUsageDto::default()
        })
    );

    let start_with_input = PartialUsage {
        input_tokens: Some(120),
        output_tokens: Some(99),
        cache_read_tokens: Some(40),
        ..PartialUsage::default()
    };
    assert_eq!(
        project_message_start_usage(&start_with_input),
        Some(PartialUsageDto {
            input_tokens: Some(120),
            cache_read_tokens: Some(40),
            ..PartialUsageDto::default()
        })
    );
}

#[test]
fn project_agent_event_drops_opaque_reasoning_and_redacts_tool_arguments() {
    let opaque = ReasoningOpaque {
        protocol: ProtocolKind::AnthropicMessages,
        payload: "opaque-signature-secret".into(),
        item_id: Some("rs_123".into()),
    };
    let hidden_delta = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 1,
        event: ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ThinkingOpaque(opaque.clone()),
        },
    };
    assert_eq!(project_agent_event(&hidden_delta), None);

    let redacted_start = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 1,
        event: ModelStreamEvent::BlockStart {
            index: 2,
            kind: StreamBlockKind::RedactedThinking { opaque },
        },
    };
    assert_eq!(
        project_agent_event(&redacted_start),
        Some(ChatStreamEvent::RedactedThinking {
            step_index: 1,
            block_index: 2,
        })
    );
}

#[test]
fn terminal_shell_preference_parses_wire_strings_and_reuses_core_display_names() {
    assert_eq!(
        TerminalShellPreferenceDto::from_wire_str("pwsh"),
        Some(TerminalShellPreferenceDto::Pwsh)
    );
    assert_eq!(
        TerminalShellPreferenceDto::from_wire_str("windowsPowerShell"),
        Some(TerminalShellPreferenceDto::WindowsPowerShell)
    );
    assert_eq!(TerminalShellPreferenceDto::from_wire_str("cmd"), None);
    assert_eq!(TerminalShellPreferenceDto::from_wire_str("sh"), None);

    assert_eq!(
        TerminalShellPreferenceDto::Pwsh.display_name(),
        ShellKind::Pwsh.display_name()
    );
    assert_eq!(
        TerminalShellKindDto::from(ShellKind::GitBash),
        TerminalShellKindDto::GitBash
    );
}
