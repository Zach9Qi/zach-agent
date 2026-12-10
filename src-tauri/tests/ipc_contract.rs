//! T-012 / T-018（ADR-0010 / ADR-0011）IPC 契约测试与真实 `RuntimeAuthority` ACL 正/负向测试。
//!
//! 锁住全部 9 个应用命令的 JSON 入参键名、DTO `camelCase` 字段与 `deny_unknown_fields`、
//! 双端黄金 DTO 契约、`SessionDetailDto` 安全投影零残留、`ChatStreamEnvelope` 事件标签与 `IpcErrorCode` 枚举、
//! 二次脱敏规则，以及 `tauri::test::mock_builder` + `generate_context!()` 下的最小授权边界。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use agent_core::{
    AgentEvent, ApprovalRequest, BoxFuture, ContentBlock, CoreError, Hook, ImageSource, Message,
    ModelRequest, ModelResponse, ModelStreamEvent, PartialUsage, ProtocolKind, ReasoningOpaque,
    RiskLevel, Role, RunOutcome, SecretString, SessionRecord, StopReason, StoredMessage,
    StreamBlockDelta, StreamBlockKind, TokenUsage, ToolOutput, ToolOutputChannel,
    ToolResultContent, TraceEntry, TraceStepStatus, TraceToolRecord, TraceToolStatus,
    TurnOutcomeRecord,
};
use agent_runtime::{
    ApprovalDecisionDto, ApprovalRiskLevelDto, AuthModeDto, BuiltinToolDefaultsDto,
    BuiltinToolPolicyActionDto, CancelRunAck, CancelRunInput, ChatMessageDto, ChatMessageRoleDto,
    ChatRuntime, ChatStreamEnvelope, ChatStreamEvent, CustomConnectionDto, CustomPolicyRuleDto,
    DEFAULT_DENIED_PATH_PATTERNS, DeleteProviderProfileInput, DeleteSessionAck, IpcError,
    IpcErrorCode, LiveModelProgressTracker, ModelRefDto, PartialUsageDto, PlatformDto,
    PolicyEffectKindDto, ProtocolKindDto, ProviderPresetDto, ProviderPresetIdDto,
    ProviderProfileDto, ReasoningEffortDto, RefreshProviderModelsInput, RenameSessionInput,
    ResolveApprovalAck, ResolveApprovalInput, RewindAffectedFileDto, RewindFileActionDto,
    RewindPreviewDto, RewindSessionInput, RewindSessionResultDto, RunFinishedOutcomeDto,
    RuntimeStatusDto, SaveProviderProfileInput, SaveSecurityPolicyInput, SecurityPolicyDto,
    SendMessageInput, SessionDetailDto, SessionIdInput, SessionSummaryDto, SetActiveModelInput,
    SetMaxStepsInput, SetModelFavoriteInput, SetReasoningEffortInput, SetSessionWorkspaceInput,
    SetTerminalShellInput, StartRunAck, StopReasonDto, SyncProviderModelsInput,
    SyncProviderModelsResult, TerminalShellKindDto, TerminalShellOptionDto,
    TerminalShellPreferenceDto, TerminalShellSyntaxDto, TerminalShellsDto, TestProviderModelInput,
    TestProviderModelResult, TokenUsageDto, ToolCallStatusDto, ToolOutputChannelDto, ToolOutputDto,
    ToolResultContentDto, TraceStepDto, TraceStepStatusDto, WorkspaceBoundaryDto,
    finish_tool_output_redactor, list_provider_preset_dtos, new_tool_output_line_redactor,
    project_agent_event, project_session_detail, to_ipc_error,
};
use serde_json::{Value, json};
use tauri::Manager;
use tauri::ipc::{CallbackFn, InvokeBody};
use tauri::webview::InvokeRequest;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use zach_agent_lib::{KeychainCredentialStore, configure_builder};

use super::common::{MemoryDriver, TempDir};

fn temp_config_dir(tag: &str) -> TempDir {
    TempDir::created("ipc-contract", tag, None)
}

fn local_origin() -> tauri::Url {
    if cfg!(any(windows, target_os = "android")) {
        "http://tauri.localhost/"
    } else {
        "tauri://localhost/"
    }
    .parse()
    .expect("本地测试 Origin 应合法")
}

fn remote_origin() -> tauri::Url {
    "https://evil.example.com/"
        .parse()
        .expect("远端测试 Origin 应合法")
}

fn make_invoke(cmd: &str, origin: tauri::Url, body: Value) -> InvokeRequest {
    InvokeRequest {
        cmd: cmd.to_owned(),
        callback: CallbackFn(0),
        error: CallbackFn(1),
        url: origin,
        body: InvokeBody::Json(body),
        headers: Default::default(),
        invoke_key: tauri::test::INVOKE_KEY.to_owned(),
    }
}

fn sorted_keys(value: &Value) -> Vec<&str> {
    let mut keys: Vec<&str> = value
        .as_object()
        .expect("期望 JSON 对象")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    keys
}

fn no_proxy_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("构造测试 reqwest::Client 失败")
}

#[test]
fn runtime_status_dto_serializes_with_exact_camel_case_keys_and_no_secret_fields() {
    let dto = RuntimeStatusDto {
        platform: PlatformDto::current(),
        active_profile_id: Some("anthropic".to_owned()),
        active_model: Some("claude-sonnet-4-5".to_owned()),
        reasoning_effort: None,
        supported_reasoning_efforts: vec![
            ReasoningEffortDto::Low,
            ReasoningEffortDto::Medium,
            ReasoningEffortDto::High,
            ReasoningEffortDto::XHigh,
            ReasoningEffortDto::Max,
        ],
        profiles: vec![ProviderProfileDto {
            id: "anthropic".to_owned(),
            name: "Anthropic".to_owned(),
            preset: ProviderPresetIdDto::Anthropic,
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: provider_anthropic::DEFAULT_BASE_URL.to_owned(),
            custom: None,
            max_output_tokens: None,
            synced_models: Vec::new(),
            custom_models: vec!["claude-sonnet-4-5".to_owned()],
            supports_model_listing: true,
            api_key_configured: false,
        }],
        provider_presets: list_provider_preset_dtos(),
        favorite_models: Vec::new(),
        recent_models: Vec::new(),
        max_steps: None,
    };
    let val = serde_json::to_value(&dto).unwrap();
    assert_eq!(
        sorted_keys(&val),
        [
            "activeModel",
            "activeProfileId",
            "favoriteModels",
            "maxSteps",
            "platform",
            "profiles",
            "providerPresets",
            "reasoningEffort",
            "recentModels",
            "supportedReasoningEfforts",
        ]
    );
    assert_eq!(val["activeProfileId"], "anthropic");
    assert_eq!(val["activeModel"], "claude-sonnet-4-5");
    assert_eq!(val["reasoningEffort"], Value::Null);
    assert_eq!(
        val["supportedReasoningEfforts"],
        json!(["low", "medium", "high", "xhigh", "max"])
    );
    assert_eq!(val["maxSteps"], Value::Null);
    assert!(matches!(
        val["platform"].as_str(),
        Some("macos" | "windows" | "linux")
    ));
    let profile_val = &val["profiles"][0];
    assert_eq!(
        sorted_keys(profile_val),
        [
            "apiKeyConfigured",
            "baseUrl",
            "customModels",
            "id",
            "maxOutputTokens",
            "name",
            "preset",
            "protocol",
            "supportsModelListing",
            "syncedModels",
        ]
    );
    assert_eq!(profile_val["preset"], "anthropic");
    assert_eq!(profile_val["protocol"], "anthropic_messages");
    assert_eq!(profile_val["maxOutputTokens"], Value::Null);
    assert_eq!(profile_val["supportsModelListing"], true);
    assert_eq!(profile_val["apiKeyConfigured"], false);

    let presets = val["providerPresets"].as_array().expect("应为预设数组");
    assert_eq!(presets.len(), 7);
    assert_eq!(
        sorted_keys(&presets[0]),
        [
            "baseUrl",
            "defaultModels",
            "id",
            "name",
            "protocol",
            "supportsModelListing",
        ]
    );

    let bearer_val = serde_json::to_value(AuthModeDto::Bearer).unwrap();
    assert_eq!(bearer_val, "bearer");
    assert_eq!(serde_json::to_value(PlatformDto::Macos).unwrap(), "macos");
    assert_eq!(
        serde_json::to_value(PlatformDto::Windows).unwrap(),
        "windows"
    );
    assert_eq!(serde_json::to_value(PlatformDto::Linux).unwrap(), "linux");
}

#[test]
fn save_provider_profile_and_sync_inputs_enforce_camel_case_deny_unknown_fields_and_redacted_debug()
{
    let parsed: SaveProviderProfileInput = serde_json::from_value(json!({
        "id": "ant-relay",
        "name": "Anthropic 中转",
        "preset": "custom",
        "custom": {
            "protocol": "anthropic_messages",
            "baseUrl": "https://relay.example.com",
            "authMode": "bearer"
        },
        "maxOutputTokens": 4096,
        "syncedModels": ["claude-sonnet-4-5"],
        "customModels": ["claude-opus-4-1"],
        "apiKey": "sk-ant-secret-debug-check-999",
        "clearApiKey": false,
        "activate": true,
        "preferredModel": "claude-sonnet-4-5"
    }))
    .expect("合法 SaveProviderProfileInput 应反序列化成功");
    assert_eq!(parsed.id, "ant-relay");
    assert_eq!(parsed.preset, ProviderPresetIdDto::Custom);
    assert_eq!(
        parsed.custom,
        Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: "https://relay.example.com".into(),
            auth_mode: Some(AuthModeDto::Bearer),
            include_usage: None,
        })
    );
    assert_eq!(parsed.max_output_tokens, Some(4096));
    assert!(!parsed.clear_api_key);
    assert_eq!(
        parsed.api_key.as_ref().map(SecretString::expose),
        Some("sk-ant-secret-debug-check-999")
    );

    let debug = format!("{parsed:?}");
    assert!(
        !debug.contains("sk-ant-secret-debug-check-999"),
        "Debug 不得泄露明文密钥：{debug}"
    );
    assert!(
        debug.contains("[REDACTED]"),
        "Debug 应输出 [REDACTED]：{debug}"
    );

    // 省略可选字段与 null apiKey 均合法
    let omitted: SaveProviderProfileInput = serde_json::from_value(json!({
        "id": "p1",
        "name": "P1",
        "preset": "openai"
    }))
    .unwrap();
    assert!(omitted.api_key.is_none());
    assert!(!omitted.clear_api_key);
    assert!(omitted.custom.is_none());

    let null_key: SaveProviderProfileInput = serde_json::from_value(json!({
        "id": "p1",
        "name": "P1",
        "preset": "anthropic",
        "apiKey": null
    }))
    .unwrap();
    assert!(null_key.api_key.is_none());

    // 已删除旧字段与未知字段必须被 deny_unknown_fields 拒绝
    for rejected_save in [
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "extraField": true }),
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "protocol": "anthropic_messages" }),
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "baseUrl": "https://api.anthropic.com" }),
        json!({ "id": "p1", "name": "P1", "preset": "anthropic", "anthropic": { "authMode": "api_key" } }),
        json!({ "id": "p1", "name": "P1", "preset": "deepseek", "openaiChat": { "includeUsage": true } }),
        json!({ "id": "p1", "name": "P1", "preset": "deepseek", "systemRole": "system" }),
        json!({ "id": "p1", "name": "P1", "preset": "deepseek", "maxTokensParam": "max_tokens" }),
        json!({
            "id": "p1",
            "name": "P1",
            "preset": "custom",
            "custom": {
                "protocol": "openai_chat_completions",
                "baseUrl": "https://relay.example.com",
                "systemRole": "system"
            }
        }),
        json!({
            "id": "p1",
            "name": "P1",
            "preset": "custom",
            "custom": {
                "protocol": "openai_chat_completions",
                "baseUrl": "https://relay.example.com",
                "maxTokensParam": "max_tokens"
            }
        }),
    ] {
        assert!(
            serde_json::from_value::<SaveProviderProfileInput>(rejected_save.clone()).is_err(),
            "SaveProviderProfileInput 必须拒绝已删除/未知字段：{rejected_save}"
        );
    }

    let sync_input: SyncProviderModelsInput = serde_json::from_value(json!({
        "preset": "custom",
        "custom": {
            "protocol": "openai_chat_completions",
            "baseUrl": "https://relay.example.com"
        },
        "apiKey": "sk-sync-secret-check-888"
    }))
    .unwrap();
    let sync_debug = format!("{sync_input:?}");
    assert!(!sync_debug.contains("sk-sync-secret-check-888"));
    assert!(sync_debug.contains("[REDACTED]"));

    for rejected_sync in [
        json!({ "preset": "anthropic", "unknown": 1 }),
        json!({ "preset": "anthropic", "protocol": "anthropic_messages" }),
        json!({ "preset": "anthropic", "baseUrl": "https://api.anthropic.com" }),
        json!({ "preset": "anthropic", "anthropic": { "authMode": "api_key" } }),
        json!({ "preset": "deepseek", "openaiChat": { "includeUsage": true } }),
        json!({ "preset": "deepseek", "systemRole": "system" }),
        json!({ "preset": "deepseek", "maxTokensParam": "max_tokens" }),
    ] {
        assert!(
            serde_json::from_value::<SyncProviderModelsInput>(rejected_sync.clone()).is_err(),
            "SyncProviderModelsInput 必须拒绝已删除/未知字段：{rejected_sync}"
        );
    }

    // ProviderPresetDto 与 ProviderProfileDto 同样拒绝未知与已删除字段
    assert!(
        serde_json::from_value::<ProviderPresetDto>(json!({
            "id": "anthropic",
            "name": "Anthropic",
            "protocol": "anthropic_messages",
            "baseUrl": "https://api.anthropic.com",
            "supportsModelListing": true,
            "defaultModels": [],
            "extra": 1
        }))
        .is_err()
    );
    assert!(
        serde_json::from_value::<ProviderProfileDto>(json!({
            "id": "ant-main",
            "name": "Anthropic",
            "preset": "anthropic",
            "protocol": "anthropic_messages",
            "baseUrl": "https://api.anthropic.com",
            "anthropic": { "authMode": "api_key" },
            "maxOutputTokens": null,
            "syncedModels": [],
            "customModels": [],
            "supportsModelListing": true,
            "apiKeyConfigured": false
        }))
        .is_err()
    );

    assert!(
        serde_json::from_value::<SaveSecurityPolicyInput>(json!({
            "builtinDefaults": {
                "fileRead": "allow",
                "fileList": "allow",
                "fileWrite": "ask",
                "fileEdit": "ask",
                "terminalExec": "ask"
            },
            "customRules": [],
            "deniedPathPatterns": [],
            "enableHighRiskCommandBaseline": false
        }))
        .is_err(),
        "SaveSecurityPolicyInput 必须在反序列化期拒绝试图关闭高危命令基线的字段"
    );
}

#[test]
fn send_message_and_cancel_run_inputs_enforce_camel_case_and_deny_unknown_fields() {
    let send_new: SendMessageInput = serde_json::from_value(json!({
        "content": "你好"
    }))
    .unwrap();
    assert_eq!(send_new.session_id, None);
    assert_eq!(send_new.content, "你好");

    let send_null: SendMessageInput = serde_json::from_value(json!({
        "sessionId": null,
        "content": "你好"
    }))
    .unwrap();
    assert_eq!(send_null.session_id, None);

    let send_existing: SendMessageInput = serde_json::from_value(json!({
        "sessionId": "sess-1",
        "content": "继续"
    }))
    .unwrap();
    assert_eq!(send_existing.session_id.as_deref(), Some("sess-1"));

    assert!(
        serde_json::from_value::<SendMessageInput>(json!({
            "content": "你好",
            "session_id": "wrong-case"
        }))
        .is_err(),
        "SendMessageInput 必须拒绝 snake_case 或未知字段"
    );

    let cancel_min: CancelRunInput = serde_json::from_value(json!({
        "sessionId": "sess-1"
    }))
    .unwrap();
    assert_eq!(cancel_min.session_id, "sess-1");
    assert_eq!(cancel_min.run_id, None);

    let cancel_full: CancelRunInput = serde_json::from_value(json!({
        "sessionId": "sess-1",
        "runId": "run-2"
    }))
    .unwrap();
    assert_eq!(cancel_full.run_id.as_deref(), Some("run-2"));

    assert!(
        serde_json::from_value::<CancelRunInput>(json!({
            "sessionId": "sess-1",
            "unexpected": 1
        }))
        .is_err(),
        "CancelRunInput 必须拒绝未知字段"
    );

    let start_ack = serde_json::to_value(StartRunAck {
        session_id: "sess-1".into(),
        run_id: "run-1".into(),
        workspace_root: None,
    })
    .unwrap();
    assert_eq!(sorted_keys(&start_ack), ["runId", "sessionId"]);

    let start_ack_ws = serde_json::to_value(StartRunAck {
        session_id: "sess-1".into(),
        run_id: "run-1".into(),
        workspace_root: Some("/repo/app".into()),
    })
    .unwrap();
    assert_eq!(
        sorted_keys(&start_ack_ws),
        ["runId", "sessionId", "workspaceRoot"]
    );

    let send_with_ws: SendMessageInput = serde_json::from_value(json!({
        "sessionId": null,
        "content": "读取代码",
        "workspaceRoot": "/repo/app"
    }))
    .unwrap();
    assert_eq!(send_with_ws.workspace_root.as_deref(), Some("/repo/app"));

    let cancel_ack = serde_json::to_value(CancelRunAck { accepted: true }).unwrap();
    assert_eq!(sorted_keys(&cancel_ack), ["accepted"]);
}

#[test]
fn token_usage_and_ipc_error_codes_match_contract() {
    let min_usage = serde_json::to_value(TokenUsageDto {
        input_tokens: 10,
        output_tokens: 20,
        ..TokenUsageDto::default()
    })
    .unwrap();
    assert_eq!(sorted_keys(&min_usage), ["inputTokens", "outputTokens"]);

    let full_usage = serde_json::to_value(TokenUsageDto {
        input_tokens: 10,
        output_tokens: 20,
        cache_read_tokens: Some(3),
        cache_creation_tokens: Some(4),
        reasoning_tokens: Some(5),
        total_tokens: Some(30),
    })
    .unwrap();
    assert_eq!(
        sorted_keys(&full_usage),
        [
            "cacheCreationTokens",
            "cacheReadTokens",
            "inputTokens",
            "outputTokens",
            "reasoningTokens",
            "totalTokens",
        ]
    );

    let expected_codes = [
        (IpcErrorCode::InvalidInput, "INVALID_INPUT"),
        (IpcErrorCode::InvalidWorkspace, "INVALID_WORKSPACE"),
        (IpcErrorCode::MissingApiKey, "MISSING_API_KEY"),
        (IpcErrorCode::CredentialError, "CREDENTIAL_ERROR"),
        (IpcErrorCode::RunAlreadyActive, "RUN_ALREADY_ACTIVE"),
        (IpcErrorCode::ProviderError, "PROVIDER_ERROR"),
        (IpcErrorCode::StorageError, "STORAGE_ERROR"),
        (IpcErrorCode::InternalError, "INTERNAL_ERROR"),
    ];
    for (variant, expected) in expected_codes {
        assert_eq!(serde_json::to_value(variant).unwrap(), json!(expected));
        let err = IpcError {
            code: variant,
            message: "测试消息".into(),
            retryable: false,
        };
        let v = serde_json::to_value(&err).unwrap();
        assert_eq!(sorted_keys(&v), ["code", "message", "retryable"]);
        assert_eq!(v["code"], expected);
    }
}

#[test]
fn chat_stream_envelope_serializes_all_variants_with_snake_tags_and_camel_fields() {
    let cases = vec![
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 0,
                event: ChatStreamEvent::RunStarted,
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 0,
                "type": "run_started"
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 1,
                event: ChatStreamEvent::UserMessageCommitted {
                    message_id: "s1:msg:0".into(),
                    turn_seq: 0,
                    created_at_ms: 1_733_100_010_000,
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 1,
                "type": "user_message_committed",
                "messageId": "s1:msg:0",
                "turnSeq": 0,
                "createdAtMs": 1_733_100_010_000_i64
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 1,
                event: ChatStreamEvent::StepStarted {
                    step_index: 0,
                    model: Some("claude-sonnet-4-5".into()),
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 1,
                "type": "step_started",
                "stepIndex": 0,
                "model": "claude-sonnet-4-5"
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 2,
                event: ChatStreamEvent::ModelFinished {
                    step_index: 0,
                    model: Some("claude-sonnet-4-5-20250929".into()),
                    first_token_ms: Some(180),
                    model_duration_ms: 950,
                    usage: TokenUsageDto {
                        input_tokens: 12,
                        output_tokens: 34,
                        ..TokenUsageDto::default()
                    },
                    stop_reason: Some(StopReasonDto::EndTurn),
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 2,
                "type": "model_finished",
                "stepIndex": 0,
                "model": "claude-sonnet-4-5-20250929",
                "firstTokenMs": 180,
                "modelDurationMs": 950,
                "usage": { "inputTokens": 12, "outputTokens": 34 },
                "stopReason": { "kind": "end_turn" }
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 2,
                event: ChatStreamEvent::ThinkingDelta {
                    step_index: 0,
                    block_index: 0,
                    delta: "思考中".into(),
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 2,
                "type": "thinking_delta",
                "stepIndex": 0,
                "blockIndex": 0,
                "delta": "思考中"
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 3,
                event: ChatStreamEvent::TextDelta {
                    step_index: 0,
                    block_index: 1,
                    delta: "你好".into(),
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 3,
                "type": "text_delta",
                "stepIndex": 0,
                "blockIndex": 1,
                "delta": "你好"
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 4,
                event: ChatStreamEvent::StepFinished {
                    step_index: 0,
                    duration_ms: 1234,
                    first_token_ms: Some(180),
                    model_duration_ms: Some(950),
                    usage: TokenUsageDto {
                        input_tokens: 12,
                        output_tokens: 34,
                        ..TokenUsageDto::default()
                    },
                    stop_reason: Some(StopReasonDto::EndTurn),
                    model: Some("claude-sonnet-4-5".into()),
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 4,
                "type": "step_finished",
                "stepIndex": 0,
                "durationMs": 1234,
                "firstTokenMs": 180,
                "modelDurationMs": 950,
                "usage": { "inputTokens": 12, "outputTokens": 34 },
                "stopReason": { "kind": "end_turn" },
                "model": "claude-sonnet-4-5"
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 5,
                event: ChatStreamEvent::RunFinished {
                    outcome: RunFinishedOutcomeDto::Completed,
                    usage: TokenUsageDto {
                        input_tokens: 12,
                        output_tokens: 34,
                        ..TokenUsageDto::default()
                    },
                    finished_at_ms: 1_733_100_030_000,
                    error: None,
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 5,
                "type": "run_finished",
                "outcome": "completed",
                "usage": {
                    "inputTokens": 12,
                    "outputTokens": 34
                },
                "finishedAtMs": 1_733_100_030_000_i64
            }),
        ),
        (
            ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: 6,
                event: ChatStreamEvent::RunFinished {
                    outcome: RunFinishedOutcomeDto::Failed,
                    usage: TokenUsageDto::default(),
                    finished_at_ms: 1_733_100_040_000,
                    error: Some(IpcError {
                        code: IpcErrorCode::ProviderError,
                        message: "网关拒绝".into(),
                        retryable: true,
                    }),
                },
            },
            json!({
                "sessionId": "s1",
                "runId": "r1",
                "seq": 6,
                "type": "run_finished",
                "outcome": "failed",
                "usage": {
                    "inputTokens": 0,
                    "outputTokens": 0
                },
                "finishedAtMs": 1_733_100_040_000_i64,
                "error": {
                    "code": "PROVIDER_ERROR",
                    "message": "网关拒绝",
                    "retryable": true
                }
            }),
        ),
    ];

    for (envelope, expected) in cases {
        assert_eq!(serde_json::to_value(&envelope).unwrap(), expected);
    }

    assert_eq!(
        serde_json::to_value(RunFinishedOutcomeDto::Cancelled).unwrap(),
        "cancelled"
    );
    assert_eq!(
        serde_json::to_value(RunFinishedOutcomeDto::MaxStepsExceeded).unwrap(),
        "max_steps_exceeded"
    );
}

#[test]
fn to_ipc_error_maps_core_errors_and_redacts_all_secret_patterns() {
    let provider_err = CoreError::Provider {
        code: Some("authentication_error".into()),
        message: concat!(
            "认证失败 sk-ant-api03-secret-99999 ",
            "Bearer gw_bearer_token_123 ",
            "Bearer \"quoted_bearer_124\" ",
            "x-api-key: raw_key_42 ",
            "x-api-key=eq_key_55 ",
            "{\"x-api-key\": \"json_key_66\", \"x-api-key\" : \"spaced_json_key_67\", ",
            "\"authorization\": \"Bearer json_auth_77\", \"authorization\" : \"Basic spaced_auth_78\"} ",
            "Authorization: raw_auth_88 ",
            "Authorization: Bearer \"quoted_auth_bearer_89\" ",
            "Authorization: Basic 'quoted_basic_90'"
        )
        .into(),
        retryable: true,
        status_code: Some(401),
    };
    let mapped = to_ipc_error(&provider_err);
    assert_eq!(mapped.code, IpcErrorCode::ProviderError);
    assert!(mapped.retryable);
    for leak in [
        "sk-ant-api03-secret-99999",
        "gw_bearer_token_123",
        "quoted_bearer_124",
        "raw_key_42",
        "eq_key_55",
        "json_key_66",
        "spaced_json_key_67",
        "json_auth_77",
        "spaced_auth_78",
        "raw_auth_88",
        "quoted_auth_bearer_89",
        "quoted_basic_90",
    ] {
        assert!(
            !mapped.message.contains(leak),
            "错误消息未擦除敏感片段 `{leak}`：{}",
            mapped.message
        );
    }
    assert!(mapped.message.contains("[REDACTED]"));

    assert_eq!(
        to_ipc_error(&CoreError::InvalidInput {
            message: "坏输入".into()
        })
        .code,
        IpcErrorCode::InvalidInput
    );
    assert_eq!(
        to_ipc_error(&CoreError::Credential {
            message: "钥匙串失败".into()
        })
        .code,
        IpcErrorCode::CredentialError
    );
    assert_eq!(
        to_ipc_error(&CoreError::Storage {
            message: "存储失败".into()
        })
        .code,
        IpcErrorCode::StorageError
    );
    assert_eq!(
        to_ipc_error(&CoreError::Internal {
            message: "task-123456 内部故障 sk-internal-123456".into()
        }),
        IpcError {
            code: IpcErrorCode::InternalError,
            message: "内核内部错误: task-123456 内部故障 [REDACTED]".into(),
            retryable: false,
        }
    );
}

#[test]
fn acl_allows_all_nine_commands_from_main_local_origin() {
    // 启本地最小 HTTP 应答服务器，验证 send_message 在真实 mock_builder + ACL 下也能走完命令绑定与通道反序列化。
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    let (addr, server_handle) = rt.block_on(async {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 4096];
                let _ = socket.read(&mut buf).await;
                let sse = concat!(
                    "event: message_start\n",
                    "data: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_acl\",\"model\":\"claude-sonnet-4-5\",\"usage\":{\"input_tokens\":1,\"output_tokens\":0}}}\n\n",
                    "event: content_block_start\n",
                    "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n",
                    "event: content_block_delta\n",
                    "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"ok\"}}\n\n",
                    "event: content_block_stop\n",
                    "data: {\"type\":\"content_block_stop\",\"index\":0}\n\n",
                    "event: message_delta\n",
                    "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\n",
                    "event: message_stop\n",
                    "data: {\"type\":\"message_stop\"}\n\n",
                );
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    sse.len(),
                    sse
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });
        (addr, handle)
    });

    let tmp = temp_config_dir("acl-allow");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-acl-test",
        driver,
    ));
    let chat_runtime =
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client()).unwrap();

    let app = configure_builder(tauri::test::mock_builder(), Some(chat_runtime))
        .build(tauri::generate_context!())
        .expect("构建 mock 应用失败");

    // 通过 app.run_return 真实执行 .setup 生命周期，验证 setup 自动创建 main 窗口且 5 个命令全过 ACL。
    let verified = Arc::new(AtomicBool::new(false));
    let verified_cb = Arc::clone(&verified);
    let base_url = format!("http://{addr}");
    app.run_return(move |app_handle, event| {
        if !matches!(event, tauri::RunEvent::Ready) {
            return;
        }
        let main_window = app_handle
            .get_webview_window("main")
            .expect("configure_builder .setup 应自动创建 main 窗口");

        // 1. app_info
        let info_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke("app_info", local_origin(), json!({})),
        )
        .expect("main 本地源调用 app_info 应通过 ACL");
        let info_json: Value = info_res.deserialize().expect("反序列化 AppInfo 失败");
        assert_eq!(info_json["coreName"], "agent-core");

        // 2. get_runtime_status
        let status_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke("get_runtime_status", local_origin(), json!({})),
        )
        .expect("main 本地源调用 get_runtime_status 应通过 ACL");
        let status_json: Value = status_res
            .deserialize()
            .expect("反序列化 RuntimeStatusDto 失败");
        assert_eq!(status_json["activeProfileId"], Value::Null);
        assert_eq!(status_json["activeModel"], Value::Null);
        assert_eq!(status_json["profiles"], json!([]));
        assert_eq!(
            status_json["providerPresets"]
                .as_array()
                .expect("providerPresets 应为数组")
                .len(),
            7
        );

        // 3. save_provider_profile (新建自定义配置指向本地 mock 并激活，使用 { input } 键名)
        let save_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "save_provider_profile",
                local_origin(),
                json!({
                    "input": {
                        "id": "acl-mock",
                        "name": "Anthropic",
                        "preset": "custom",
                        "custom": {
                            "protocol": "anthropic_messages",
                            "baseUrl": base_url,
                            "authMode": "api_key"
                        },
                        "syncedModels": [],
                        "customModels": ["claude-sonnet-4-5"],
                        "apiKey": "sk-ant-acl-test-123456",
                        "activate": true,
                        "preferredModel": "claude-sonnet-4-5"
                    }
                }),
            ),
        )
        .expect("main 本地源调用 save_provider_profile 应通过 ACL");
        let saved_json: Value = save_res
            .deserialize()
            .expect("反序列化 save_provider_profile 返回失败");
        let saved_mock = saved_json["profiles"]
            .as_array()
            .expect("profiles 应为数组")
            .iter()
            .find(|p| p["id"] == "acl-mock")
            .expect("应包含新建的 acl-mock 配置");
        assert_eq!(saved_mock["apiKeyConfigured"], true);

        // 3b. set_active_model (使用 { input } 键名)
        let active_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "set_active_model",
                local_origin(),
                json!({
                    "input": {
                        "profileId": "acl-mock",
                        "model": "claude-sonnet-4-5"
                    }
                }),
            ),
        )
        .expect("main 本地源调用 set_active_model 应通过 ACL");
        let active_dto: RuntimeStatusDto = active_res
            .deserialize()
            .expect("反序列化 set_active_model 返回失败");
        assert_eq!(active_dto.active_model.as_deref(), Some("claude-sonnet-4-5"));

        // 3b2. set_reasoning_effort 与 set_max_steps
        let effort_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "set_reasoning_effort",
                local_origin(),
                json!({
                    "input": {
                        "effort": "high"
                    }
                }),
            ),
        )
        .expect("main 本地源调用 set_reasoning_effort 应通过 ACL");
        let effort_dto: RuntimeStatusDto = effort_res
            .deserialize()
            .expect("反序列化 set_reasoning_effort 返回失败");
        assert_eq!(effort_dto.reasoning_effort, Some(ReasoningEffortDto::High));

        let fav_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "set_model_favorite",
                local_origin(),
                json!({
                    "input": {
                        "profileId": "acl-mock",
                        "model": "claude-sonnet-4-5",
                        "favorite": true
                    }
                }),
            ),
        )
        .expect("main 本地源调用 set_model_favorite 应通过 ACL");
        let fav_dto: RuntimeStatusDto = fav_res
            .deserialize()
            .expect("反序列化 set_model_favorite 返回失败");
        assert_eq!(
            fav_dto.favorite_models,
            vec![ModelRefDto {
                profile_id: "acl-mock".into(),
                model: "claude-sonnet-4-5".into(),
            }]
        );
        assert!(
            fav_dto.recent_models.is_empty(),
            "仅切换选中模型不得写入最近使用记录"
        );

        let steps_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "set_max_steps",
                local_origin(),
                json!({ "input": { "maxSteps": 12 } }),
            ),
        )
        .expect("main 本地源调用 set_max_steps 应通过 ACL");
        let steps_dto: RuntimeStatusDto = steps_res
            .deserialize()
            .expect("反序列化 set_max_steps 返回失败");
        assert_eq!(steps_dto.max_steps, Some(12));

        // 3c. delete_provider_profile (不存在 ID 返回业务 INVALID_INPUT 证明 ACL 放行)
        let del_profile_err = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "delete_provider_profile",
                local_origin(),
                json!({ "input": { "profileId": "non-existent-profile" } }),
            ),
        )
        .expect_err("删除不存在 Profile 应返回业务错误");
        let del_profile_val: Value =
            serde_json::from_str(&del_profile_err.to_string()).expect("应返回结构化 IpcError");
        assert_eq!(del_profile_val["code"], "INVALID_INPUT");

        // 3d. sync_provider_models (空 apiKey 返回业务 INVALID_INPUT 证明 ACL 放行)
        let sync_err = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "sync_provider_models",
                local_origin(),
                json!({
                    "input": {
                        "preset": "anthropic",
                        "apiKey": ""
                    }
                }),
            ),
        )
        .expect_err("空 apiKey 同步应返回业务错误");
        let sync_val: Value =
            serde_json::from_str(&sync_err.to_string()).expect("应返回结构化 IpcError");
        assert_eq!(sync_val["code"], "INVALID_INPUT");

        // 3d2. refresh_provider_models (不存在 profileId 返回业务 INVALID_INPUT 证明 ACL 放行与入参绑定)
        let refresh_err = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "refresh_provider_models",
                local_origin(),
                json!({
                    "input": {
                        "profileId": "non-existent-profile"
                    }
                }),
            ),
        )
        .expect_err("不存在 profileId 刷新模型应返回业务错误");
        let refresh_val: Value =
            serde_json::from_str(&refresh_err.to_string()).expect("应返回结构化 IpcError");
        assert_eq!(refresh_val["code"], "INVALID_INPUT");

        // 3d3. test_provider_model (空 model 返回业务 INVALID_INPUT 证明 ACL 放行与入参绑定)
        let probe_err = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "test_provider_model",
                local_origin(),
                json!({
                    "input": {
                        "preset": "anthropic",
                        "model": "   "
                    }
                }),
            ),
        )
        .expect_err("空白模型名连通探测应返回业务错误");
        let probe_val: Value =
            serde_json::from_str(&probe_err.to_string()).expect("应返回结构化 IpcError");
        assert_eq!(probe_val["code"], "INVALID_INPUT");

        // 3e. get_security_policy & save_security_policy
        let shells_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke("get_terminal_shells", local_origin(), json!({})),
        )
        .expect("main 本地源调用 get_terminal_shells 应通过 ACL");
        let _shells_dto: TerminalShellsDto = shells_res
            .deserialize()
            .expect("反序列化 TerminalShellsDto 失败");

        let set_shell_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "set_terminal_shell",
                local_origin(),
                json!({ "input": { "shell": null } }),
            ),
        )
        .expect("main 本地源调用 set_terminal_shell 应通过 ACL");
        let set_shell_dto: TerminalShellsDto = set_shell_res
            .deserialize()
            .expect("反序列化 set_terminal_shell 返回失败");
        assert_eq!(set_shell_dto.selected, None);

        let policy_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke("get_security_policy", local_origin(), json!({})),
        )
        .expect("main 本地源调用 get_security_policy 应通过 ACL");
        let policy_dto: SecurityPolicyDto = policy_res
            .deserialize()
            .expect("反序列化 SecurityPolicyDto 失败");
        assert!(policy_dto.enable_high_risk_command_baseline);

        let save_policy_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "save_security_policy",
                local_origin(),
                json!({
                    "input": {
                        "builtinDefaults": {
                            "fileRead": "allow",
                            "fileList": "allow",
                            "fileWrite": "ask",
                            "fileEdit": "ask",
                            "terminalExec": "ask"
                        },
                        "customRules": [],
                        "deniedPathPatterns": ["**/.env"]
                    }
                }),
            ),
        )
        .expect("main 本地源调用 save_security_policy 应通过 ACL");
        let saved_policy: SecurityPolicyDto = save_policy_res
            .deserialize()
            .expect("反序列化 save_security_policy 返回失败");
        assert_eq!(saved_policy.denied_path_patterns, vec!["**/.env"]);

        // 4. send_message (使用 { input, onEvent } 键名)
        let send_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "send_message",
                local_origin(),
                json!({
                    "input": {
                        "sessionId": null,
                        "content": "ping"
                    },
                    "onEvent": "__CHANNEL__:1"
                }),
            ),
        )
        .expect("main 本地源调用 send_message 应通过 ACL");
        let ack: StartRunAck = send_res.deserialize().expect("反序列化 StartRunAck 失败");
        assert!(!ack.session_id.is_empty());
        assert!(!ack.run_id.is_empty());

        // 5. cancel_run (使用 { input } 键名)
        let cancel_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "cancel_run",
                local_origin(),
                json!({
                    "input": {
                        "sessionId": ack.session_id,
                        "runId": ack.run_id
                    }
                }),
            ),
        )
        .expect("main 本地源调用 cancel_run 应通过 ACL");
        let _cancel_ack: CancelRunAck = cancel_res
            .deserialize()
            .expect("反序列化 CancelRunAck 失败");

        // 6. list_sessions
        let list_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke("list_sessions", local_origin(), json!({})),
        )
        .expect("main 本地源调用 list_sessions 应通过 ACL");
        let sessions: Vec<SessionSummaryDto> = list_res
            .deserialize()
            .expect("反序列化 list_sessions 返回失败");
        assert!(
            sessions.iter().any(|s| s.id == ack.session_id),
            "list_sessions 应包含新建会话"
        );

        // 7. get_session_detail (使用 { input } 键名)
        let detail_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "get_session_detail",
                local_origin(),
                json!({ "input": { "sessionId": ack.session_id } }),
            ),
        )
        .expect("main 本地源调用 get_session_detail 应通过 ACL");
        let detail: SessionDetailDto = detail_res
            .deserialize()
            .expect("反序列化 SessionDetailDto 失败");
        assert_eq!(detail.session.id, ack.session_id);

        // 8. rename_session (使用 { input } 键名)
        let rename_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "rename_session",
                local_origin(),
                json!({
                    "input": {
                        "sessionId": ack.session_id,
                        "title": "ACL 重命名测试"
                    }
                }),
            ),
        )
        .expect("main 本地源调用 rename_session 应通过 ACL");
        let renamed: SessionSummaryDto = rename_res
            .deserialize()
            .expect("反序列化 rename_session 返回失败");
        assert_eq!(renamed.title, "ACL 重命名测试");

        // 9. delete_session (对不存在 ID 幂等删除验证 ACL 放行，避免与刚启动的后台运行撞锁)
        let delete_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "delete_session",
                local_origin(),
                json!({ "input": { "sessionId": "non-existent-acl-session" } }),
            ),
        )
        .expect("main 本地源调用 delete_session 应通过 ACL");
        let delete_ack: DeleteSessionAck = delete_res
            .deserialize()
            .expect("反序列化 DeleteSessionAck 失败");
        assert!(!delete_ack.deleted);

        // 10. set_session_workspace (清空不存在会话返回业务 INVALID_INPUT 而非 ACL 拒绝)
        let ws_err = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "set_session_workspace",
                local_origin(),
                json!({ "input": { "sessionId": "non-existent-acl-session", "workspaceRoot": null } }),
            ),
        )
        .expect_err("不存在会话应返回业务错误而非成功");
        let ws_err_val: Value =
            serde_json::from_str(&ws_err.to_string()).expect("业务错误应为结构化 IpcError JSON");
        assert_eq!(ws_err_val["code"], "INVALID_INPUT");

        // 11. resolve_approval (不存在待审批槽位幂等返回 { resolved: false })
        let resolve_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "resolve_approval",
                local_origin(),
                json!({
                    "input": {
                        "sessionId": ack.session_id,
                        "runId": "run-not-matching",
                        "toolUseId": "tu-1",
                        "decision": "once"
                    }
                }),
            ),
        )
        .expect("main 本地源调用 resolve_approval 应通过 ACL");
        let resolve_ack: ResolveApprovalAck = resolve_res
            .deserialize()
            .expect("反序列化 ResolveApprovalAck 失败");
        assert!(!resolve_ack.resolved);

        // 12. preview_rewind & rewind_session (不存在会话返回业务 INVALID_INPUT 而非 ACL 拒绝)
        for cmd in ["preview_rewind", "rewind_session"] {
            let rewind_err = tauri::test::get_ipc_response(
                &main_window,
                make_invoke(
                    cmd,
                    local_origin(),
                    json!({
                        "input": {
                            "sessionId": "non-existent-acl-session",
                            "messageId": "non-existent-acl-session:msg:0"
                        }
                    }),
                ),
            )
            .expect_err("不存在会话应返回业务错误而非成功");
            let err_val: Value = serde_json::from_str(&rewind_err.to_string())
                .expect("业务错误应为结构化 IpcError JSON");
            assert_eq!(err_val["code"], "INVALID_INPUT");
        }

        // main 本地源调用 plugin:window|is_maximized 应通过 ACL，供自绘标题栏同步最大化/还原图标。
        let is_max_res = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "plugin:window|is_maximized",
                local_origin(),
                json!({ "label": "main" }),
            ),
        )
        .expect("main 本地源调用 plugin:window|is_maximized 应通过 ACL");
        let is_max: bool = is_max_res
            .deserialize()
            .expect("反序列化 is_maximized 返回值失败");
        assert!(!is_max);

        verified_cb.store(true, Ordering::SeqCst);
        main_window.close().expect("关闭测试 main 窗口失败");
    });
    assert!(
        verified.load(Ordering::SeqCst),
        "MockRuntime 应触发 RunEvent::Ready 并完成 ACL 正向断言"
    );

    server_handle.abort();
    rt.block_on(async {
        let _ = server_handle.await;
    });
}

#[test]
fn acl_rejects_non_main_window_remote_origin_and_undeclared_event_listen() {
    let tmp = temp_config_dir("acl-deny");
    let driver = Arc::new(MemoryDriver::default());
    let creds = Arc::new(KeychainCredentialStore::with_driver(
        "zach-agent-acl-deny",
        driver,
    ));
    let chat_runtime =
        ChatRuntime::with_components(tmp.config_dir(), creds, no_proxy_client()).unwrap();

    let app = configure_builder(tauri::test::mock_builder(), Some(chat_runtime))
        .build(tauri::generate_context!())
        .expect("构建 mock 应用失败");

    let verified = Arc::new(AtomicBool::new(false));
    let verified_cb = Arc::clone(&verified);
    app.run_return(move |app_handle, event| {
        if !matches!(event, tauri::RunEvent::Ready) {
            return;
        }
        let main_window = app_handle
            .get_webview_window("main")
            .expect("configure_builder .setup 应自动创建 main 窗口");
        let secondary_window =
            tauri::WebviewWindowBuilder::new(app_handle, "secondary", Default::default())
                .build()
                .expect("创建辅助窗口失败");

        let all_commands = [
            ("app_info", json!({})),
            ("get_runtime_status", json!({})),
            (
                "save_provider_profile",
                json!({
                    "input": {
                        "id": "ant-1",
                        "name": "Anthropic",
                        "preset": "anthropic"
                    }
                }),
            ),
            (
                "delete_provider_profile",
                json!({ "input": { "profileId": "ant-1" } }),
            ),
            (
                "set_active_model",
                json!({ "input": { "profileId": "ant-1", "model": "claude-sonnet-4-5" } }),
            ),
            (
                "set_reasoning_effort",
                json!({ "input": { "effort": "high" } }),
            ),
            (
                "set_model_favorite",
                json!({ "input": { "profileId": "ant-1", "model": "claude-sonnet-4-5", "favorite": true } }),
            ),
            ("set_max_steps", json!({ "input": { "maxSteps": 16 } })),
            ("get_terminal_shells", json!({})),
            ("set_terminal_shell", json!({ "input": { "shell": null } })),
            (
                "sync_provider_models",
                json!({
                    "input": {
                        "preset": "anthropic"
                    }
                }),
            ),
            (
                "refresh_provider_models",
                json!({
                    "input": {
                        "profileId": "ant-1"
                    }
                }),
            ),
            (
                "test_provider_model",
                json!({
                    "input": {
                        "profileId": "ant-1",
                        "preset": "anthropic",
                        "model": "claude-sonnet-4-5"
                    }
                }),
            ),
            ("get_security_policy", json!({})),
            (
                "save_security_policy",
                json!({
                    "input": {
                        "builtinDefaults": {
                            "fileRead": "allow",
                            "fileList": "allow",
                            "fileWrite": "ask",
                            "fileEdit": "ask",
                            "terminalExec": "ask"
                        },
                        "customRules": [],
                        "deniedPathPatterns": []
                    }
                }),
            ),
            (
                "send_message",
                json!({
                    "input": { "sessionId": null, "content": "hi" },
                    "onEvent": "__CHANNEL__:1"
                }),
            ),
            ("cancel_run", json!({ "input": { "sessionId": "s1" } })),
            ("list_sessions", json!({})),
            (
                "get_session_detail",
                json!({ "input": { "sessionId": "s1" } }),
            ),
            (
                "rename_session",
                json!({ "input": { "sessionId": "s1", "title": "新标题" } }),
            ),
            ("delete_session", json!({ "input": { "sessionId": "s1" } })),
            (
                "set_session_workspace",
                json!({ "input": { "sessionId": "s1", "workspaceRoot": null } }),
            ),
            (
                "resolve_approval",
                json!({
                    "input": {
                        "sessionId": "s1",
                        "runId": "r1",
                        "toolUseId": "tu-1",
                        "decision": "once"
                    }
                }),
            ),
            (
                "preview_rewind",
                json!({
                    "input": {
                        "sessionId": "s1",
                        "messageId": "s1:msg:0"
                    }
                }),
            ),
            (
                "rewind_session",
                json!({
                    "input": {
                        "sessionId": "s1",
                        "messageId": "s1:msg:0"
                    }
                }),
            ),
        ];

        // 1. 非 main 窗口调用任意应用命令均应被 RuntimeAuthority 拒绝
        for (cmd, body) in &all_commands {
            let err = tauri::test::get_ipc_response(
                &secondary_window,
                make_invoke(cmd, local_origin(), body.clone()),
            )
            .expect_err(&format!("非 main 窗口调用 {cmd} 必须被 ACL 拒绝"));
            let text = err.to_string();
            assert!(
                text.contains("not allowed") || text.contains("ACL") || text.contains("permission"),
                "非 main 窗口拒绝信息应来自 ACL，实际：{text}"
            );
        }

        // 2. main 窗口在远端 Origin 调用任意应用命令均应被 RuntimeAuthority 拒绝
        for (cmd, body) in &all_commands {
            let err = tauri::test::get_ipc_response(
                &main_window,
                make_invoke(cmd, remote_origin(), body.clone()),
            )
            .expect_err(&format!("远端 Origin 调用 {cmd} 必须被 ACL 拒绝"));
            let text = err.to_string();
            assert!(
                text.contains("not allowed") || text.contains("ACL") || text.contains("permission"),
                "远端 Origin 拒绝信息应来自 ACL，实际：{text}"
            );
        }

        // 3. main 窗口本地 Origin 调用未声明的 plugin:event|listen 与 plugin:dialog|save 必须被 RuntimeAuthority 拒绝
        let event_err = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "plugin:event|listen",
                local_origin(),
                json!({
                    "event": "chat-stream",
                    "target": { "kind": "Any" },
                    "handler": 1
                }),
            ),
        )
        .expect_err("未声明的 plugin:event|listen 必须被 ACL 拒绝");
        let event_text = event_err.to_string();
        assert!(
            event_text.contains("not allowed")
                || event_text.contains("ACL")
                || event_text.contains("permission"),
            "plugin:event|listen 拒绝信息应来自 ACL，实际：{event_text}"
        );

        let save_dialog_err = tauri::test::get_ipc_response(
            &main_window,
            make_invoke("plugin:dialog|save", local_origin(), json!({})),
        )
        .expect_err("仅授予 dialog:allow-open，未声明的 plugin:dialog|save 必须被 ACL 拒绝");
        let save_dialog_text = save_dialog_err.to_string();
        assert!(
            save_dialog_text.contains("not allowed")
                || save_dialog_text.contains("ACL")
                || save_dialog_text.contains("permission"),
            "plugin:dialog|save 拒绝信息应来自 ACL，实际：{save_dialog_text}"
        );

        let secondary_open_err = tauri::test::get_ipc_response(
            &secondary_window,
            make_invoke("plugin:dialog|open", local_origin(), json!({})),
        )
        .expect_err("非 main 窗口调用 plugin:dialog|open 必须被 ACL 拒绝");
        let secondary_open_text = secondary_open_err.to_string();
        assert!(
            secondary_open_text.contains("not allowed")
                || secondary_open_text.contains("ACL")
                || secondary_open_text.contains("permission"),
            "非 main 窗口调用 plugin:dialog|open 拒绝信息应来自 ACL，实际：{secondary_open_text}"
        );

        let secondary_is_max_err = tauri::test::get_ipc_response(
            &secondary_window,
            make_invoke(
                "plugin:window|is_maximized",
                local_origin(),
                json!({ "label": "secondary" }),
            ),
        )
        .expect_err("非 main 窗口调用 plugin:window|is_maximized 必须被 ACL 拒绝");
        let secondary_is_max_text = secondary_is_max_err.to_string();
        assert!(
            secondary_is_max_text.contains("not allowed")
                || secondary_is_max_text.contains("ACL")
                || secondary_is_max_text.contains("permission"),
            "非 main 窗口调用 plugin:window|is_maximized 拒绝信息应来自 ACL，实际：{secondary_is_max_text}"
        );

        let remote_is_max_err = tauri::test::get_ipc_response(
            &main_window,
            make_invoke(
                "plugin:window|is_maximized",
                remote_origin(),
                json!({ "label": "main" }),
            ),
        )
        .expect_err("远端 Origin 调用 plugin:window|is_maximized 必须被 ACL 拒绝");
        let remote_is_max_text = remote_is_max_err.to_string();
        assert!(
            remote_is_max_text.contains("not allowed")
                || remote_is_max_text.contains("ACL")
                || remote_is_max_text.contains("permission"),
            "远端 Origin 调用 plugin:window|is_maximized 拒绝信息应来自 ACL，实际：{remote_is_max_text}"
        );

        verified_cb.store(true, Ordering::SeqCst);
        secondary_window.close().expect("关闭辅助测试窗口失败");
        main_window.close().expect("关闭测试 main 窗口失败");
    });
    assert!(
        verified.load(Ordering::SeqCst),
        "MockRuntime 应触发 RunEvent::Ready 并完成 ACL 负向断言"
    );
}

#[test]
fn session_dtos_align_with_shared_golden_fixture_and_deny_unknown_fields() {
    const GOLDEN_RAW: &str = include_str!("../../src/test/fixtures/session-ipc-golden.json");
    let golden: Value = serde_json::from_str(GOLDEN_RAW).expect("黄金 DTO JSON 必须合法");

    let sid_input: SessionIdInput = serde_json::from_value(golden["sessionIdInput"].clone())
        .expect("黄金 SessionIdInput 应反序列化成功");
    assert_eq!(sid_input.session_id, "sess-golden-1");
    assert!(
        serde_json::from_value::<SessionIdInput>(json!({ "session_id": "s1" })).is_err(),
        "SessionIdInput 必须拒绝 snake_case"
    );
    assert!(
        serde_json::from_value::<SessionIdInput>(json!({ "sessionId": "s1", "extra": 1 })).is_err(),
        "SessionIdInput 必须拒绝未知字段"
    );

    let rename_input: RenameSessionInput =
        serde_json::from_value(golden["renameSessionInput"].clone())
            .expect("黄金 RenameSessionInput 应反序列化成功");
    assert_eq!(rename_input.session_id, "sess-golden-1");
    assert_eq!(rename_input.title, "重构存储层契约");
    assert!(
        serde_json::from_value::<RenameSessionInput>(json!({
            "sessionId": "s1",
            "title": "x",
            "extra": true
        }))
        .is_err(),
        "RenameSessionInput 必须拒绝未知字段"
    );

    let summary_with_model = SessionSummaryDto::from_record(
        SessionRecord {
            id: "sess-golden-1".into(),
            title: "重构存储层契约".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: None,
            created_at_ms: 1_733_100_000_000,
            updated_at_ms: 1_733_100_050_000,
        },
        false,
    );
    assert_eq!(
        serde_json::to_value(&summary_with_model).unwrap(),
        golden["sessionSummary"]
    );

    let summary_without_model = SessionSummaryDto::from_record(
        SessionRecord {
            id: "sess-golden-2".into(),
            title: "无模型字段旧会话".into(),
            model: None,
            workspace_root: None,
            created_at_ms: 1_733_000_000_000,
            updated_at_ms: 1_733_000_010_000,
        },
        true,
    );
    let without_model_val = serde_json::to_value(&summary_without_model).unwrap();
    assert_eq!(without_model_val, golden["sessionSummaryWithoutModel"]);
    assert!(
        without_model_val.get("model").is_none(),
        "model 为 None 时必须省略该键"
    );
    assert!(
        without_model_val.get("workspaceRoot").is_none(),
        "workspaceRoot 为 None 时必须省略该键"
    );

    let delete_ack = DeleteSessionAck { deleted: true };
    assert_eq!(
        serde_json::to_value(delete_ack).unwrap(),
        golden["deleteSessionAck"]
    );

    let detail = project_session_detail(
        SessionRecord {
            id: "sess-golden-1".into(),
            title: "重构存储层契约".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: None,
            created_at_ms: 1_733_100_000_000,
            updated_at_ms: 1_733_100_050_000,
        },
        &[
            StoredMessage {
                id: "m-user-1".into(),
                session_id: "sess-golden-1".into(),
                seq: 0,
                message: Message {
                    role: Role::User,
                    content: vec![ContentBlock::Text {
                        text: "请总结本次持久化改造".into(),
                    }],
                },
                created_at_ms: 1_733_100_010_000,
            },
            StoredMessage {
                id: "m-asst-1".into(),
                session_id: "sess-golden-1".into(),
                seq: 1,
                message: Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text {
                        text: "第一段结论".into(),
                    }],
                },
                created_at_ms: 1_733_100_020_000,
            },
            StoredMessage {
                id: "m-asst-2".into(),
                session_id: "sess-golden-1".into(),
                seq: 2,
                message: Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text {
                        text: "第二段细节".into(),
                    }],
                },
                created_at_ms: 1_733_100_030_000,
            },
        ],
        &[],
        &[],
        false,
    );
    assert_eq!(
        serde_json::to_value(&detail).unwrap(),
        golden["sessionDetail"]
    );
    assert_eq!(
        detail.messages[0],
        ChatMessageDto {
            id: "m-user-1".into(),
            role: ChatMessageRoleDto::User,
            content: "请总结本次持久化改造".into(),
            created_at_ms: 1_733_100_010_000,
            status: None,
            usage: None,
            steps: Vec::new(),
        }
    );
    // 无 Trace 且无推理/工具块的旧会话：不输出 usage 与 steps 键，保持 T-018 冻结形状。
    let legacy_assistant = serde_json::to_value(&detail.messages[1]).unwrap();
    assert!(legacy_assistant.get("usage").is_none());
    assert!(legacy_assistant.get("steps").is_none());
}

#[test]
fn project_session_detail_excludes_tool_results_opaque_and_all_secret_patterns() {
    let session = SessionRecord {
        id: "sess-redact-check".into(),
        title: "安全投影测试".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: None,
        created_at_ms: 1000,
        updated_at_ms: 2000,
    };

    let messages = vec![
        // 乱序传入以验证按 seq ASC 划分，以及首条 User 前孤立记录归虚拟前置区间。
        StoredMessage {
            id: "m-orphan-tool".into(),
            session_id: "sess-redact-check".into(),
            seq: 1,
            message: Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "orphan-tu".into(),
                    content: vec![ToolResultContent::Text(
                        "orphan ghp_OrphanLeakToken1234567890".into(),
                    )],
                    is_error: false,
                }],
            },
            created_at_ms: 1002,
        },
        StoredMessage {
            id: "m-orphan-asst".into(),
            session_id: "sess-redact-check".into(),
            seq: 0,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "前置系统问候".into(),
                }],
            },
            created_at_ms: 1001,
        },
        StoredMessage {
            id: "m-u1".into(),
            session_id: "sess-redact-check".into(),
            seq: 2,
            message: Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "检查环境变量".into(),
                }],
            },
            created_at_ms: 1010,
        },
        StoredMessage {
            id: "m-a1".into(),
            session_id: "sess-redact-check".into(),
            seq: 3,
            message: Message {
                role: Role::Assistant,
                content: vec![
                    ContentBlock::Thinking {
                        text: "思考过程不应混入正文".into(),
                        opaque: Some(ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: "sig_secret_thinking_opaque_payload_001".into(),
                            item_id: Some("rs_thinking_001".into()),
                        }),
                    },
                    ContentBlock::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::OpenAiResponses,
                            payload: "enc_secret_redacted_opaque_payload_002".into(),
                            item_id: Some("rs_redacted_002".into()),
                        },
                    },
                    ContentBlock::ToolUse {
                        id: "tu-secret".into(),
                        name: "shell".into(),
                        input: json!({
                            "cmd": "env",
                            "api_key": "sk-tool-arg-secret-999"
                        }),
                    },
                    ContentBlock::Text { text: "".into() },
                    ContentBlock::Text {
                        text: "正在分析配置".into(),
                    },
                ],
            },
            created_at_ms: 1020,
        },
        StoredMessage {
            id: "m-t1".into(),
            session_id: "sess-redact-check".into(),
            seq: 4,
            message: Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "tu-secret".into(),
                    content: vec![ToolResultContent::Text(
                        concat!(
                            "GITHUB_TOKEN=ghp_SecretToken1234567890abcd ",
                            "AWS_KEY=AKIAIOSFODNN7EXAMPLE ",
                            "api_key=raw_inline_api_key_secret ",
                            "password=super_secret_db_pwd ",
                            "DSN=https://dbuser:dbpass999@internal.example.com/prod"
                        )
                        .into(),
                    )],
                    is_error: false,
                }],
            },
            created_at_ms: 1030,
        },
        StoredMessage {
            id: "m-a2".into(),
            session_id: "sess-redact-check".into(),
            seq: 5,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::Text {
                    text: "已核验完成，未发现异常。".into(),
                }],
            },
            created_at_ms: 1040,
        },
        // 第 2 回合仅含工具交互与思考，无任何 Assistant Text，不输出空助手消息或 tool 消息。
        StoredMessage {
            id: "m-u2".into(),
            session_id: "sess-redact-check".into(),
            seq: 6,
            message: Message {
                role: Role::User,
                content: vec![ContentBlock::Text {
                    text: "只运行工具".into(),
                }],
            },
            created_at_ms: 1050,
        },
        StoredMessage {
            id: "m-a3".into(),
            session_id: "sess-redact-check".into(),
            seq: 7,
            message: Message {
                role: Role::Assistant,
                content: vec![ContentBlock::ToolUse {
                    id: "tu-only".into(),
                    name: "read".into(),
                    input: json!({ "path": ".env" }),
                }],
            },
            created_at_ms: 1060,
        },
        StoredMessage {
            id: "m-t2".into(),
            session_id: "sess-redact-check".into(),
            seq: 8,
            message: Message {
                role: Role::Tool,
                content: vec![ContentBlock::ToolResult {
                    tool_use_id: "tu-only".into(),
                    content: vec![ToolResultContent::Text(
                        "password=turn2_hidden_secret".into(),
                    )],
                    is_error: false,
                }],
            },
            created_at_ms: 1070,
        },
    ];

    let detail = project_session_detail(session, &messages, &[], &[], false);
    // T-019：无 Trace 的旧会话中含推理或工具块的 Assistant 合成只读兜底步骤，
    // 仅工具交互的第 2 回合因此输出正文为空、只带步骤的助手消息（仍不输出 tool 消息）。
    assert_eq!(detail.messages.len(), 5);
    assert_eq!(detail.messages[0].role, ChatMessageRoleDto::Assistant);
    assert_eq!(detail.messages[0].content, "前置系统问候");
    assert_eq!(detail.messages[1].role, ChatMessageRoleDto::User);
    assert_eq!(detail.messages[1].content, "检查环境变量");
    assert_eq!(detail.messages[2].role, ChatMessageRoleDto::Assistant);
    assert_eq!(
        detail.messages[2].content,
        "正在分析配置\n\n已核验完成，未发现异常。"
    );
    assert_eq!(detail.messages[3].role, ChatMessageRoleDto::User);
    assert_eq!(detail.messages[3].content, "只运行工具");
    assert!(
        !detail.messages[2].content.contains("思考过程不应混入正文"),
        "推理文本只能出现在步骤 thinkingText，绝不混入正文"
    );

    let fallback = &detail.messages[2].steps;
    assert_eq!(
        fallback.len(),
        2,
        "m-a1 合成兜底步骤后 steps 非空，尾部纯文本 m-a2 亦合成兜底步骤承载正文（ADR-0017）"
    );
    assert_eq!(fallback[0].id, "m-a1:step");
    assert_eq!(fallback[0].duration_ms, None);
    assert_eq!(fallback[0].status, TraceStepStatusDto::Completed);
    assert_eq!(
        fallback[0].thinking_text.as_deref(),
        Some("思考过程不应混入正文")
    );
    assert_eq!(fallback[0].has_redacted_thinking, Some(true));
    assert_eq!(fallback[0].text.as_deref(), Some("正在分析配置"));
    assert_eq!(fallback[0].tool_calls.len(), 1);
    assert_eq!(fallback[0].tool_calls[0].tool_use_id, "tu-secret");
    assert_eq!(fallback[0].tool_calls[0].arguments["api_key"], "[REDACTED]");
    assert_eq!(
        fallback[0].tool_calls[0].status,
        ToolCallStatusDto::Completed
    );
    assert_eq!(fallback[1].id, "m-a2:step");
    assert_eq!(fallback[1].step_index, 1);
    assert_eq!(fallback[1].duration_ms, None);
    assert_eq!(fallback[1].status, TraceStepStatusDto::Completed);
    assert_eq!(
        fallback[1].text.as_deref(),
        Some("已核验完成，未发现异常。")
    );
    assert!(fallback[1].tool_calls.is_empty());
    assert!(detail.messages[2].usage.is_none(), "无 Trace 不合成用量");

    assert_eq!(detail.messages[4].role, ChatMessageRoleDto::Assistant);
    assert_eq!(detail.messages[4].id, "m-a3");
    assert_eq!(detail.messages[4].content, "");
    assert_eq!(detail.messages[4].steps.len(), 1);
    assert_eq!(detail.messages[4].steps[0].tool_calls[0].tool_name, "read");

    let serialized = serde_json::to_string(&detail).expect("序列化 SessionDetailDto 失败");
    for forbidden in [
        "\"role\":\"tool\"",
        "opaque",
        "sig_secret_thinking_opaque_payload_001",
        "enc_secret_redacted_opaque_payload_002",
        "rs_thinking_001",
        "rs_redacted_002",
        "sk-tool-arg-secret-999",
        "ghp_",
        "AKIA",
        "raw_inline_api_key_secret",
        "super_secret_db_pwd",
        "dbuser:dbpass999@",
        "turn2_hidden_secret",
        "orphan ghp_",
        "payload",
        "item_id",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "SessionDetailDto 序列化 JSON 泄露禁止字段 `{forbidden}`：{serialized}"
        );
    }
}

// --- T-019：流事件扩展、步骤对齐投影与共享黄金 DTO（ADR-0011 第 4、6 节） ---

fn golden_fixture() -> Value {
    const GOLDEN_RAW: &str = include_str!("../../src/test/fixtures/session-ipc-golden.json");
    serde_json::from_str(GOLDEN_RAW).expect("黄金 DTO JSON 必须合法")
}

fn stored(id: &str, seq: u64, role: Role, content: Vec<ContentBlock>) -> StoredMessage {
    StoredMessage {
        id: id.into(),
        session_id: "sess-golden-3".into(),
        seq,
        message: Message { role, content },
        created_at_ms: 1_733_200_000_000 + i64::try_from(seq).unwrap_or_default(),
    }
}

fn text_output(text: &str, is_error: bool) -> ToolOutput {
    ToolOutput {
        content: vec![ToolResultContent::Text(text.into())],
        is_error,
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "黄金样本需完整列出两回合消息与 Trace"
)]
fn golden_steps_inputs() -> (SessionRecord, Vec<StoredMessage>, Vec<TraceEntry>) {
    let session = SessionRecord {
        id: "sess-golden-3".into(),
        title: "多工具时间轴".into(),
        model: Some("claude-sonnet-4-5".into()),
        workspace_root: None,
        created_at_ms: 1_733_200_000_000,
        updated_at_ms: 1_733_200_100_000,
    };
    let secret_args = json!({ "cmd": "env", "api_key": "sk-ant-api03-GOLDENSECRET01" });
    let messages = vec![
        stored(
            "m-u1",
            0,
            Role::User,
            vec![ContentBlock::Text {
                text: "读取配置并总结".into(),
            }],
        ),
        stored(
            "m-a1",
            1,
            Role::Assistant,
            vec![
                ContentBlock::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "redacted_opaque_must_not_leak_002".into(),
                        item_id: None,
                    },
                },
                ContentBlock::Thinking {
                    text: "先读 README".into(),
                    opaque: Some(ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "sig_opaque_must_not_leak_001".into(),
                        item_id: None,
                    }),
                },
                ContentBlock::Text { text: "".into() },
                ContentBlock::Text {
                    text: "先检查 README 与环境。".into(),
                },
                ContentBlock::ToolUse {
                    id: "tu-1".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "README.md" }),
                },
                ContentBlock::ToolUse {
                    id: "tu-2".into(),
                    name: "run_cmd".into(),
                    input: secret_args.clone(),
                },
                ContentBlock::Text {
                    text: "已完成工具读取。".into(),
                },
            ],
        ),
        stored(
            "m-t1",
            2,
            Role::Tool,
            vec![
                ContentBlock::ToolResult {
                    tool_use_id: "tu-1".into(),
                    content: vec![ToolResultContent::Text("# 标题".into())],
                    is_error: false,
                },
                ContentBlock::ToolResult {
                    tool_use_id: "tu-2".into(),
                    content: vec![ToolResultContent::Text(
                        "TOKEN=ghp_GoldenLeak0123456789abcdefABCD".into(),
                    )],
                    is_error: true,
                },
            ],
        ),
        stored(
            "m-a2",
            3,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "配置正常".into(),
            }],
        ),
        stored(
            "m-u2",
            4,
            Role::User,
            vec![ContentBlock::Text {
                text: "再试一次".into(),
            }],
        ),
        // 第 3 回合：工具执行中被用户停止，发给模型的 ToolResult 仍为 is_error: true。
        stored(
            "m-u3",
            5,
            Role::User,
            vec![ContentBlock::Text {
                text: "构建一下".into(),
            }],
        ),
        stored(
            "m-a3",
            6,
            Role::Assistant,
            vec![ContentBlock::ToolUse {
                id: "tu-3".into(),
                name: "run_cmd".into(),
                input: json!({ "cmd": "cargo build" }),
            }],
        ),
        stored(
            "m-t3",
            7,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu-3".into(),
                content: vec![ToolResultContent::Text("工具调用因取消而中止".into())],
                is_error: true,
            }],
        ),
    ];
    let traces = vec![
        // 故意倒序传入，验证投影自行按运行与步序排列。
        TraceEntry {
            id: "run-g:step:1".into(),
            session_id: "sess-golden-3".into(),
            run_id: "run-g".into(),
            turn_seq: 0,
            step_index: 1,
            status: TraceStepStatus::Completed,
            error: None,
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 800,
            first_token_ms: Some(250),
            model_duration_ms: Some(780),
            stop_reason: Some(StopReason::EndTurn),
            usage: TokenUsage {
                input_tokens: 150,
                output_tokens: 30,
                ..TokenUsage::default()
            },
            tool_calls: Vec::new(),
            created_at_ms: 1_733_200_000_020,
        },
        TraceEntry {
            id: "run-g:step:0".into(),
            session_id: "sess-golden-3".into(),
            run_id: "run-g".into(),
            turn_seq: 0,
            step_index: 0,
            status: TraceStepStatus::Completed,
            error: None,
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 1500,
            first_token_ms: Some(320),
            model_duration_ms: Some(1420),
            stop_reason: Some(StopReason::ToolUse),
            usage: TokenUsage {
                input_tokens: 100,
                output_tokens: 20,
                ..TokenUsage::default()
            },
            tool_calls: vec![
                TraceToolRecord {
                    tool_use_id: "tu-1".into(),
                    tool_name: "read_file".into(),
                    arguments: json!({ "path": "README.md" }),
                    output: text_output("# 标题", false),
                    duration_ms: 12,
                    status: TraceToolStatus::Completed,
                },
                TraceToolRecord {
                    tool_use_id: "tu-2".into(),
                    tool_name: "run_cmd".into(),
                    arguments: secret_args,
                    output: text_output("TOKEN=ghp_GoldenLeak0123456789abcdefABCD", true),
                    duration_ms: 30,
                    status: TraceToolStatus::Error,
                },
            ],
            created_at_ms: 1_733_200_000_010,
        },
        TraceEntry {
            id: "run-h:step:0".into(),
            session_id: "sess-golden-3".into(),
            run_id: "run-h".into(),
            turn_seq: 4,
            step_index: 0,
            status: TraceStepStatus::Failed,
            error: Some("上游拒绝 sk-ant-api03-GOLDENSECRET02".into()),
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 50,
            first_token_ms: None,
            model_duration_ms: Some(50),
            stop_reason: None,
            usage: TokenUsage::default(),
            tool_calls: Vec::new(),
            created_at_ms: 1_733_200_000_040,
        },
        TraceEntry {
            id: "run-i:step:0".into(),
            session_id: "sess-golden-3".into(),
            run_id: "run-i".into(),
            turn_seq: 5,
            step_index: 0,
            status: TraceStepStatus::Cancelled,
            error: None,
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 400,
            first_token_ms: Some(110),
            model_duration_ms: Some(150),
            stop_reason: Some(StopReason::ToolUse),
            usage: TokenUsage {
                input_tokens: 80,
                output_tokens: 10,
                ..TokenUsage::default()
            },
            tool_calls: vec![TraceToolRecord {
                tool_use_id: "tu-3".into(),
                tool_name: "run_cmd".into(),
                arguments: json!({ "cmd": "cargo build" }),
                output: text_output("工具调用因取消而中止", true),
                duration_ms: 250,
                status: TraceToolStatus::Cancelled,
            }],
            created_at_ms: 1_733_200_000_060,
        },
    ];
    (session, messages, traces)
}

#[test]
fn session_detail_with_trace_steps_matches_shared_golden_fixture_without_secrets() {
    let golden = golden_fixture();
    let (session, messages, traces) = golden_steps_inputs();
    let detail = project_session_detail(session, &messages, &traces, &[], false);
    let value = serde_json::to_value(&detail).unwrap();
    assert_eq!(value, golden["sessionDetailWithSteps"]);

    let assistant = &detail.messages[1];
    assert_eq!(assistant.id, "m-a1");
    assert_eq!(
        assistant.content,
        "先检查 README 与环境。\n\n已完成工具读取。\n\n配置正常"
    );
    assert_eq!(assistant.status, Some(RunFinishedOutcomeDto::Completed));
    assert_eq!(
        assistant.usage,
        Some(TokenUsageDto {
            input_tokens: 250,
            output_tokens: 50,
            ..TokenUsageDto::default()
        })
    );
    let step_ids: Vec<&str> = assistant.steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(step_ids, vec!["run-g:step:0", "run-g:step:1"]);
    assert_eq!(
        assistant.steps[0].thinking_text.as_deref(),
        Some("先读 README")
    );
    assert_eq!(assistant.steps[0].has_redacted_thinking, Some(true));
    assert_eq!(
        assistant.steps[0].text.as_deref(),
        Some("先检查 README 与环境。\n\n已完成工具读取。")
    );
    assert_eq!(assistant.steps[0].tool_calls.len(), 2);
    assert_eq!(
        assistant.steps[0].tool_calls[1].status,
        ToolCallStatusDto::Error
    );
    assert_eq!(assistant.steps[1].thinking_text, None);
    assert_eq!(assistant.steps[1].text.as_deref(), Some("配置正常"));

    // 第 2 回合仅有失败 Trace、无 Assistant 消息：以 Trace 标量独立生成步骤并标记失败，省略 text。
    let failed = &detail.messages[3];
    assert_eq!(failed.id, "run-h:step:0");
    assert_eq!(failed.content, "");
    assert_eq!(failed.status, Some(RunFinishedOutcomeDto::Failed));
    assert_eq!(failed.steps[0].status, TraceStepStatusDto::Failed);
    assert_eq!(failed.steps[0].text, None);
    assert!(value["messages"][3]["steps"][0].get("text").is_none());
    assert!(
        failed.steps[0]
            .error
            .as_deref()
            .unwrap()
            .contains("上游拒绝")
    );

    // 第 3 回合：执行中被停止的工具投影为 cancelled，状态与出参 isError（仍为 true）无关，且无文本时省略 text。
    let cancelled = &detail.messages[5];
    assert_eq!(cancelled.id, "m-a3");
    assert_eq!(cancelled.status, Some(RunFinishedOutcomeDto::Cancelled));
    assert_eq!(cancelled.steps[0].status, TraceStepStatusDto::Cancelled);
    assert_eq!(cancelled.steps[0].text, None);
    assert!(value["messages"][5]["steps"][0].get("text").is_none());
    let cancelled_call = &cancelled.steps[0].tool_calls[0];
    assert_eq!(cancelled_call.status, ToolCallStatusDto::Cancelled);
    assert!(cancelled_call.output.as_ref().is_some_and(|o| o.is_error));
    assert_eq!(
        value["messages"][5]["steps"][0]["toolCalls"][0]["status"],
        json!("cancelled")
    );

    let raw = serde_json::to_string(&detail).unwrap();
    for leak in [
        "sk-ant-api03-GOLDENSECRET01",
        "sk-ant-api03-GOLDENSECRET02",
        "ghp_GoldenLeak",
        "opaque",
        "redacted_opaque_must_not_leak_002",
        "sig_opaque_must_not_leak_001",
        "\"role\":\"tool\"",
    ] {
        assert!(!raw.contains(leak), "详情 DTO 泄露 `{leak}`：{raw}");
    }
}

#[test]
fn tool_status_maps_trace_record_status_and_fallback_steps_never_output_cancelled() {
    // Trace 路径：工具状态只看 TraceToolRecord.status，故意让出参 is_error 与状态相反以证明二者无关。
    let tool_use = |id: &str| ContentBlock::ToolUse {
        id: id.into(),
        name: "run_cmd".into(),
        input: json!({}),
    };
    let tool_result = |id: &str, text: &str, is_error: bool| ContentBlock::ToolResult {
        tool_use_id: id.into(),
        content: vec![ToolResultContent::Text(text.into())],
        is_error,
    };
    let messages = vec![
        user_q("u1", 0),
        stored(
            "a1",
            1,
            Role::Assistant,
            vec![tool_use("tu-c"), tool_use("tu-e"), tool_use("tu-x")],
        ),
        stored(
            "t1",
            2,
            Role::Tool,
            vec![
                tool_result("tu-c", "ok", true),
                tool_result("tu-e", "bad", false),
                tool_result("tu-x", "工具调用因取消而中止", true),
            ],
        ),
    ];
    let record = |id: &str, is_error: bool, status: TraceToolStatus| TraceToolRecord {
        tool_use_id: id.into(),
        tool_name: "run_cmd".into(),
        arguments: json!({}),
        output: text_output("x", is_error),
        duration_ms: 3,
        status,
    };
    let mut trace = trace_from(&TraceSpec {
        run: "r",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Cancelled,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &[],
        created: 1,
    });
    trace.model = Some("m".into());
    trace.tool_calls = vec![
        record("tu-c", true, TraceToolStatus::Completed),
        record("tu-e", false, TraceToolStatus::Error),
        record("tu-x", true, TraceToolStatus::Cancelled),
    ];
    let detail = project_session_detail(plain_session(), &messages, &[trace], &[], false);
    let projected: Vec<(&str, ToolCallStatusDto)> = detail.messages[1].steps[0]
        .tool_calls
        .iter()
        .map(|c| (c.tool_use_id.as_str(), c.status))
        .collect();
    assert_eq!(
        projected,
        vec![
            ("tu-c", ToolCallStatusDto::Completed),
            ("tu-e", ToolCallStatusDto::Error),
            ("tu-x", ToolCallStatusDto::Cancelled),
        ]
    );
    let wire: Vec<Value> = serde_json::to_value(&detail.messages[1].steps[0].tool_calls)
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["status"].clone())
        .collect();
    assert_eq!(
        wire,
        vec![json!("completed"), json!("error"), json!("cancelled")]
    );

    // 兜底路径（无 Trace 配对）：只按 ToolResult.is_error 取 completed/error，取消文案也不推断 cancelled。
    let fallback = project_session_detail(plain_session(), &messages, &[], &[], false);
    let fallback_statuses: Vec<(&str, ToolCallStatusDto)> = fallback.messages[1].steps[0]
        .tool_calls
        .iter()
        .map(|c| (c.tool_use_id.as_str(), c.status))
        .collect();
    assert_eq!(
        fallback_statuses,
        vec![
            ("tu-c", ToolCallStatusDto::Error),
            ("tu-e", ToolCallStatusDto::Completed),
            ("tu-x", ToolCallStatusDto::Error),
        ]
    );
}

#[test]
fn step_alignment_handles_retries_unpaired_failures_and_cross_turn_isolation() {
    let user = |id: &str, seq: u64| {
        stored(
            id,
            seq,
            Role::User,
            vec![ContentBlock::Text { text: "q".into() }],
        )
    };
    let assistant_text = |id: &str, seq: u64, text: &str| {
        stored(
            id,
            seq,
            Role::Assistant,
            vec![ContentBlock::Text { text: text.into() }],
        )
    };
    let trace = |id: &str,
                 run: &str,
                 turn: u64,
                 step: u32,
                 status: TraceStepStatus,
                 stop: Option<StopReason>,
                 created: i64| TraceEntry {
        id: id.into(),
        session_id: "sess-golden-3".into(),
        run_id: run.into(),
        turn_seq: turn,
        step_index: step,
        status,
        error: (status == TraceStepStatus::Failed).then(|| "boom".to_owned()),
        model: None,
        duration_ms: 1,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: stop,
        usage: TokenUsage {
            input_tokens: 1,
            output_tokens: 1,
            ..TokenUsage::default()
        },
        tool_calls: Vec::new(),
        created_at_ms: created,
    };

    let messages = vec![
        user("u0", 0),
        assistant_text("a1", 1, "第一轮"),
        user("u2", 2),
        assistant_text("a3", 3, "重试成功"),
    ];
    let traces = vec![
        // 第 2 回合：首跑 Step 0 模型阶段失败（无响应、无消息），重试运行成功。
        trace(
            "retry:step:0",
            "retry",
            2,
            0,
            TraceStepStatus::Completed,
            Some(StopReason::EndTurn),
            30,
        ),
        trace(
            "first:step:0",
            "first",
            2,
            0,
            TraceStepStatus::Failed,
            None,
            20,
        ),
        // 第 1 回合同 step_index 的 Trace 绝不混入第 2 回合。
        trace(
            "r0:step:0",
            "r0",
            0,
            0,
            TraceStepStatus::Completed,
            Some(StopReason::EndTurn),
            10,
        ),
    ];
    let detail = project_session_detail(
        SessionRecord {
            id: "sess-golden-3".into(),
            title: "t".into(),
            model: None,
            workspace_root: None,
            created_at_ms: 0,
            updated_at_ms: 0,
        },
        &messages,
        &traces,
        &[],
        true,
    );
    assert!(detail.is_active);
    assert_eq!(detail.messages.len(), 4);
    let turn1: Vec<&str> = detail.messages[1]
        .steps
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(turn1, vec!["r0:step:0"]);
    let turn2: Vec<&str> = detail.messages[3]
        .steps
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(
        turn2,
        vec!["first:step:0", "retry:step:0"],
        "按运行首次出现时间排序"
    );
    assert_eq!(detail.messages[3].id, "a3");
    assert_eq!(detail.messages[3].content, "重试成功");
    assert_eq!(
        detail.messages[3].status,
        Some(RunFinishedOutcomeDto::Completed)
    );
    assert_eq!(
        detail.messages[3].steps[0].status,
        TraceStepStatusDto::Failed
    );
    assert_eq!(
        detail.messages[3].steps[1].status,
        TraceStepStatusDto::Completed
    );
    assert_eq!(
        detail.messages[3].usage.map(|u| u.input_tokens),
        Some(2),
        "回合用量为该回合全部步骤之和"
    );
}

struct TraceSpec<'a> {
    run: &'a str,
    turn: u64,
    step: u32,
    status: TraceStepStatus,
    stop: Option<StopReason>,
    tool_use_ids: &'a [&'a str],
    created: i64,
}

fn trace_from(spec: &TraceSpec<'_>) -> TraceEntry {
    TraceEntry {
        id: format!("{}:step:{}", spec.run, spec.step),
        session_id: "sess-golden-3".into(),
        run_id: spec.run.into(),
        turn_seq: spec.turn,
        step_index: spec.step,
        status: spec.status,
        error: (spec.status == TraceStepStatus::Failed).then(|| "boom".to_owned()),
        model: None,
        duration_ms: 1,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: spec.stop.clone(),
        usage: TokenUsage::default(),
        tool_calls: spec
            .tool_use_ids
            .iter()
            .map(|id| TraceToolRecord {
                tool_use_id: (*id).into(),
                tool_name: "read_file".into(),
                arguments: json!({}),
                output: text_output("x", spec.status == TraceStepStatus::Failed),
                duration_ms: 1,
                status: if spec.status == TraceStepStatus::Failed {
                    TraceToolStatus::Error
                } else {
                    TraceToolStatus::Completed
                },
            })
            .collect(),
        created_at_ms: spec.created,
    }
}

fn plain_session() -> SessionRecord {
    SessionRecord {
        id: "sess-golden-3".into(),
        title: "t".into(),
        model: None,
        workspace_root: None,
        created_at_ms: 0,
        updated_at_ms: 0,
    }
}

fn user_q(id: &str, seq: u64) -> StoredMessage {
    stored(
        id,
        seq,
        Role::User,
        vec![ContentBlock::Text { text: "q".into() }],
    )
}

/// B 运行的 Assistant：推理“B思考” + 工具 tu_b；配套 Tool 结果。
fn retry_messages_with_reasoning(seq: u64) -> Vec<StoredMessage> {
    vec![
        stored(
            "b-assistant",
            seq,
            Role::Assistant,
            vec![
                ContentBlock::Thinking {
                    text: "B思考".into(),
                    opaque: None,
                },
                ContentBlock::ToolUse {
                    id: "tu_b".into(),
                    name: "read_file".into(),
                    input: json!({}),
                },
            ],
        ),
        stored(
            "b-tool",
            seq + 1,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu_b".into(),
                content: vec![ToolResultContent::Text("ok".into())],
                is_error: false,
            }],
        ),
    ]
}

#[test]
fn step_alignment_never_lets_an_unpersisted_failed_step_steal_a_later_retry_message() {
    // 守卫一：首个工具即宿主报错、消息未落盘的 Trace（stop=ToolUse），只与含其首个 tool_use_id 的消息配对。
    let mut messages = vec![user_q("u0", 0)];
    messages.extend(retry_messages_with_reasoning(1));
    let traces = vec![
        trace_from(&TraceSpec {
            run: "a",
            turn: 0,
            step: 0,
            status: TraceStepStatus::Failed,
            stop: Some(StopReason::ToolUse),
            tool_use_ids: &["tu_lost"],
            created: 10,
        }),
        trace_from(&TraceSpec {
            run: "b",
            turn: 0,
            step: 0,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::ToolUse),
            tool_use_ids: &["tu_b"],
            created: 20,
        }),
        trace_from(&TraceSpec {
            run: "b",
            turn: 0,
            step: 1,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::EndTurn),
            tool_use_ids: &[],
            created: 30,
        }),
    ];
    let detail = project_session_detail(plain_session(), &messages, &traces, &[], false);
    let steps = &detail.messages[1].steps;
    let ids: Vec<&str> = steps.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["a:step:0", "b:step:0", "b:step:1"],
        "不得多出兜底步骤"
    );
    assert_eq!(steps[0].thinking_text, None, "失败步不得抢走重试消息的推理");
    assert_eq!(steps[1].thinking_text.as_deref(), Some("B思考"));
    assert_eq!(steps[1].tool_calls[0].tool_use_id, "tu_b");

    // 守卫二：无模型响应的失败 Trace（stop=None）不消费消息，推理归属后续重试。
    let traces_none = vec![
        trace_from(&TraceSpec {
            run: "a",
            turn: 0,
            step: 0,
            status: TraceStepStatus::Failed,
            stop: None,
            tool_use_ids: &[],
            created: 10,
        }),
        trace_from(&TraceSpec {
            run: "b",
            turn: 0,
            step: 0,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::ToolUse),
            tool_use_ids: &["tu_b"],
            created: 20,
        }),
    ];
    let detail_none = project_session_detail(plain_session(), &messages, &traces_none, &[], false);
    let steps_none = &detail_none.messages[1].steps;
    let ids_none: Vec<&str> = steps_none.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(ids_none, vec!["a:step:0", "b:step:0"]);
    assert_eq!(steps_none[0].thinking_text, None);
    assert_eq!(steps_none[0].text, None);
    assert_eq!(steps_none[1].thinking_text.as_deref(), Some("B思考"));
}

#[test]
fn step_text_projection_covers_multiblock_retries_single_step_and_redaction_boundary() {
    // 1. 2 步正常工具回合 + 单步多 Text 块空块过滤 + 示例代码免脱敏与秘密严格脱敏。
    let example_text =
        "示例请求头：Authorization: Bearer example_token\n配置：{\"api_key\": \"demo\"}";
    let messages = vec![
        user_q("u0", 0),
        stored(
            "a0",
            1,
            Role::Assistant,
            vec![
                ContentBlock::Thinking {
                    text: "排查 sk-ant-api03-THINKINGSECRET99".into(),
                    opaque: None,
                },
                ContentBlock::Text { text: "".into() },
                ContentBlock::Text {
                    text: "第一段".into(),
                },
                ContentBlock::ToolUse {
                    id: "tu-1".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "a.rs", "api_key": "sk-ant-api03-ARGSECRET99" }),
                },
                ContentBlock::Text {
                    text: "第二段".into(),
                },
            ],
        ),
        stored(
            "t0",
            2,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu-1".into(),
                content: vec![ToolResultContent::Text(
                    "ghp_ToolResultLeak0123456789abcdefAB".into(),
                )],
                is_error: false,
            }],
        ),
        stored(
            "a1",
            3,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: example_text.into(),
            }],
        ),
        // 回合 2：单步纯文本问答（带 TraceEntry）。
        user_q("u1", 4),
        stored(
            "a2",
            5,
            Role::Assistant,
            vec![ContentBlock::Text {
                text: "答案".into(),
            }],
        ),
        // 回合 3：首跑未落盘失败（工具不匹配 + stop=None）后同回合重试成功，失败步不得偷取正文。
        user_q("u2", 6),
        stored(
            "a3",
            7,
            Role::Assistant,
            vec![
                ContentBlock::Text {
                    text: "重试中执行工具".into(),
                },
                ContentBlock::ToolUse {
                    id: "tu-retry".into(),
                    name: "read_file".into(),
                    input: json!({ "path": "b.rs" }),
                },
            ],
        ),
        stored(
            "t3",
            8,
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tu-retry".into(),
                content: vec![ToolResultContent::Text("ok".into())],
                is_error: false,
            }],
        ),
        stored(
            "a4",
            9,
            Role::Assistant,
            vec![ContentBlock::Text { text: "".into() }],
        ),
    ];

    let mut t0_trace = trace_from(&TraceSpec {
        run: "r1",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &[],
        created: 10,
    });
    t0_trace.tool_calls = vec![TraceToolRecord {
        tool_use_id: "tu-1".into(),
        tool_name: "read_file".into(),
        arguments: json!({ "path": "a.rs", "api_key": "sk-ant-api03-ARGSECRET99" }),
        output: text_output("ghp_ToolResultLeak0123456789abcdefAB", false),
        duration_ms: 5,
        status: TraceToolStatus::Completed,
    }];
    let mut retry_fail_none = trace_from(&TraceSpec {
        run: "r3-a",
        turn: 6,
        step: 0,
        status: TraceStepStatus::Failed,
        stop: None,
        tool_use_ids: &[],
        created: 40,
    });
    retry_fail_none.error = Some("拒绝 sk-ant-api03-ERRSECRET99".into());

    let traces = vec![
        t0_trace,
        trace_from(&TraceSpec {
            run: "r1",
            turn: 0,
            step: 1,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::EndTurn),
            tool_use_ids: &[],
            created: 20,
        }),
        trace_from(&TraceSpec {
            run: "r2",
            turn: 4,
            step: 0,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::EndTurn),
            tool_use_ids: &[],
            created: 30,
        }),
        retry_fail_none,
        trace_from(&TraceSpec {
            run: "r3-b",
            turn: 6,
            step: 0,
            status: TraceStepStatus::Failed,
            stop: Some(StopReason::ToolUse),
            tool_use_ids: &["tu-lost"],
            created: 45,
        }),
        trace_from(&TraceSpec {
            run: "r3-c",
            turn: 6,
            step: 0,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::ToolUse),
            tool_use_ids: &["tu-retry"],
            created: 50,
        }),
        trace_from(&TraceSpec {
            run: "r3-c",
            turn: 6,
            step: 1,
            status: TraceStepStatus::Completed,
            stop: Some(StopReason::EndTurn),
            tool_use_ids: &[],
            created: 60,
        }),
    ];

    let detail = project_session_detail(plain_session(), &messages, &traces, &[], false);
    let value = serde_json::to_value(&detail).unwrap();

    // 回合 1：多块过滤空串并按 "\n\n" 连接；示例代码原样保留，推理/工具/错误严格脱敏。
    let turn1 = &detail.messages[1];
    assert_eq!(turn1.steps.len(), 2);
    assert_eq!(turn1.steps[0].text.as_deref(), Some("第一段\n\n第二段"));
    assert_eq!(turn1.steps[1].text.as_deref(), Some(example_text));
    assert_eq!(turn1.content, format!("第一段\n\n第二段\n\n{example_text}"));
    assert_eq!(
        turn1.steps[0].thinking_text.as_deref(),
        Some("排查 [REDACTED]")
    );
    assert_eq!(
        turn1.steps[0].tool_calls[0].arguments["api_key"],
        "[REDACTED]"
    );
    let tool_out = match &turn1.steps[0].tool_calls[0]
        .output
        .as_ref()
        .unwrap()
        .content[0]
    {
        ToolResultContentDto::Text { text } => text.as_str(),
        ToolResultContentDto::Image { .. } => "",
    };
    assert_eq!(tool_out, "[REDACTED]");

    // 回合 2：单步纯文本带 TraceEntry。
    let turn2 = &detail.messages[3];
    assert_eq!(turn2.steps.len(), 1);
    assert_eq!(turn2.steps[0].text.as_deref(), Some("答案"));
    assert!(turn2.steps[0].tool_calls.is_empty());

    // 回合 3：两次未落盘失败步均不得偷取重试正文，空文本步省略 text。
    let turn3 = &detail.messages[5];
    assert_eq!(turn3.steps.len(), 4);
    assert_eq!(turn3.steps[0].text, None);
    assert_eq!(turn3.steps[0].error.as_deref(), Some("拒绝 [REDACTED]"));
    assert_eq!(turn3.steps[1].text, None);
    assert_eq!(turn3.steps[2].text.as_deref(), Some("重试中执行工具"));
    assert_eq!(turn3.steps[3].text, None);
    assert!(value["messages"][5]["steps"][0].get("text").is_none());
    assert!(value["messages"][5]["steps"][1].get("text").is_none());
    assert!(value["messages"][5]["steps"][3].get("text").is_none());

    let serialized = serde_json::to_string(&detail).unwrap();
    for leak in [
        "sk-ant-api03-THINKINGSECRET99",
        "sk-ant-api03-ARGSECRET99",
        "sk-ant-api03-ERRSECRET99",
        "ghp_ToolResultLeak0123456789abcdefAB",
    ] {
        assert!(!serialized.contains(leak), "投影泄露敏感值 `{leak}`");
    }

    // 2. 无 Trace 回合边界：单条纯文本不合成 steps；工具步后跟空文本消息亦不合成多余空步。
    let legacy_single = project_session_detail(
        plain_session(),
        &[
            user_q("lu0", 0),
            stored(
                "la0",
                1,
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: "仅单条纯文本".into(),
                }],
            ),
        ],
        &[],
        &[],
        false,
    );
    assert!(legacy_single.messages[1].steps.is_empty());
    let legacy_single_val = serde_json::to_value(&legacy_single).unwrap();
    assert!(legacy_single_val["messages"][1].get("steps").is_none());

    let legacy_empty_tail = project_session_detail(
        plain_session(),
        &[
            user_q("lu1", 0),
            stored(
                "la1",
                1,
                Role::Assistant,
                vec![
                    ContentBlock::Text {
                        text: "先查".into(),
                    },
                    ContentBlock::ToolUse {
                        id: "tu-l".into(),
                        name: "read_file".into(),
                        input: json!({ "path": "c.rs" }),
                    },
                ],
            ),
            stored(
                "la2",
                2,
                Role::Assistant,
                vec![ContentBlock::Text { text: "".into() }],
            ),
        ],
        &[],
        &[],
        false,
    );
    assert_eq!(legacy_empty_tail.messages[1].steps.len(), 1);
    assert_eq!(
        legacy_empty_tail.messages[1].steps[0].text.as_deref(),
        Some("先查")
    );
}

#[test]
fn history_status_reports_step_boundary_cancel_and_max_steps_instead_of_completed() {
    let mut messages = vec![user_q("u0", 0)];
    messages.extend(retry_messages_with_reasoning(1));
    let completed_tool_step = trace_from(&TraceSpec {
        run: "r",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::ToolUse),
        tool_use_ids: &["tu_b"],
        created: 10,
    });

    // 步数上限：缺失显式终态记录时回退末条 Trace（最后一步仍要求继续调用工具却没有后续步 -> max_steps_exceeded）。
    let max_steps = project_session_detail(
        plain_session(),
        &messages,
        std::slice::from_ref(&completed_tool_step),
        &[],
        false,
    );
    assert_eq!(
        max_steps.messages[1].status,
        Some(RunFinishedOutcomeDto::MaxStepsExceeded)
    );

    // 同一会话仍在运行时，最后一步 ToolUse 只说明下一步还没开始，且忽略可能残留的旧终态，不做终态推断。
    let stale_outcome = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 0,
        run_id: "r-old".into(),
        outcome: RunOutcome::MaxStepsExceeded,
        finished_at_ms: 9,
    };
    let running = project_session_detail(
        plain_session(),
        &messages,
        std::slice::from_ref(&completed_tool_step),
        std::slice::from_ref(&stale_outcome),
        true,
    );
    assert_eq!(
        running.messages[1].status,
        Some(RunFinishedOutcomeDto::Completed)
    );

    // 模型返回 stop_reason=tool_use 却不带工具块时，内核按正常完成收尾，历史不得误报步数上限。
    let mut empty_tool_use = completed_tool_step.clone();
    empty_tool_use.tool_calls.clear();
    let empty = project_session_detail(
        plain_session(),
        &messages,
        std::slice::from_ref(&empty_tool_use),
        &[],
        false,
    );
    assert_eq!(
        empty.messages[1].status,
        Some(RunFinishedOutcomeDto::Completed)
    );

    // 步间取消：内核不再写入伪步骤边界 Trace，改为写入显式 TurnOutcomeRecord(Cancelled)；
    // 历史投影据此得到 1 步（与实时流一致）、权威 Cancelled 状态与同源 finished_at_ms。
    let boundary_outcome = TurnOutcomeRecord {
        session_id: "s-plain".into(),
        turn_seq: 0,
        run_id: "r".into(),
        outcome: RunOutcome::Cancelled,
        finished_at_ms: 20,
    };
    let cancelled = project_session_detail(
        plain_session(),
        &messages,
        std::slice::from_ref(&completed_tool_step),
        std::slice::from_ref(&boundary_outcome),
        false,
    );
    assert_eq!(
        cancelled.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert_eq!(cancelled.messages[1].created_at_ms, 20);
    let ids: Vec<&str> = cancelled.messages[1]
        .steps
        .iter()
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec!["r:step:0"],
        "步间取消仅投影真实步骤，不多出伪步骤"
    );

    // 显式 Failed / MaxStepsExceeded / Completed 终态均以 TurnOutcomeRecord 为权威来源。
    for (outcome, expected) in [
        (
            RunOutcome::Failed {
                error: "upstream 500".into(),
            },
            RunFinishedOutcomeDto::Failed,
        ),
        (
            RunOutcome::MaxStepsExceeded,
            RunFinishedOutcomeDto::MaxStepsExceeded,
        ),
        (RunOutcome::Completed, RunFinishedOutcomeDto::Completed),
    ] {
        let rec = TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "r".into(),
            outcome,
            finished_at_ms: 33,
        };
        let projected = project_session_detail(
            plain_session(),
            &messages,
            std::slice::from_ref(&completed_tool_step),
            &[rec],
            false,
        );
        assert_eq!(projected.messages[1].status, Some(expected));
        assert_eq!(projected.messages[1].created_at_ms, 33);
    }

    // 首步开始前取消（0 条助手消息、0 条 Trace，但存在 TurnOutcomeRecord(Cancelled)）：绝不捏造空助手气泡。
    let empty_turn_cancelled = project_session_detail(
        plain_session(),
        &[user_q("u0", 0)],
        &[],
        &[TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "r-empty".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 50,
        }],
        false,
    );
    assert_eq!(
        empty_turn_cancelled.messages.len(),
        1,
        "首步前取消不得捏造空助手消息"
    );
    assert_eq!(
        empty_turn_cancelled.messages[0].role,
        ChatMessageRoleDto::User
    );

    // 续跑已写出新 run_id 的 Trace 但尽力写 turn_outcomes 失败导致旧 run_id 终态残留：须回退末条 Trace。
    let retry_completed = trace_from(&TraceSpec {
        run: "r-retry",
        turn: 0,
        step: 0,
        status: TraceStepStatus::Completed,
        stop: Some(StopReason::EndTurn),
        tool_use_ids: &[],
        created: 40,
    });
    let superseded = project_session_detail(
        plain_session(),
        &messages,
        &[completed_tool_step.clone(), retry_completed],
        &[TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "r".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 15,
        }],
        false,
    );
    assert_eq!(
        superseded.messages[1].status,
        Some(RunFinishedOutcomeDto::Completed)
    );
    assert_eq!(superseded.messages[1].created_at_ms, 40);

    // 模型阶段取消（已进入步、带模型）仍是真实步骤，照常输出。
    let mut model_stage = trace_from(&TraceSpec {
        run: "r",
        turn: 0,
        step: 1,
        status: TraceStepStatus::Cancelled,
        stop: None,
        tool_use_ids: &[],
        created: 20,
    });
    model_stage.model = Some("claude-sonnet-4-5".into());
    let in_step = project_session_detail(
        plain_session(),
        &messages,
        &[completed_tool_step, model_stage],
        &[TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "r".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 20,
        }],
        false,
    );
    assert_eq!(
        in_step.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    let statuses: Vec<TraceStepStatusDto> =
        in_step.messages[1].steps.iter().map(|s| s.status).collect();
    assert_eq!(
        statuses,
        vec![TraceStepStatusDto::Completed, TraceStepStatusDto::Cancelled]
    );
}

#[test]
fn stream_projection_redacts_tool_payloads_and_strips_redacted_thinking_ciphertext() {
    let golden = golden_fixture();
    let secret_args = json!({
        "path": "README.md",
        "api_key": "sk-ant-api03-STREAMSECRET01",
        "url": "https://user:pw@example.com/x?token=abc"
    });
    let events = [
        AgentEvent::StepStarted {
            session_id: "s1".into(),
            step_index: 0,
            model: Some("claude-sonnet-4-5".into()),
        },
        AgentEvent::ModelStream {
            session_id: "s1".into(),
            step_index: 0,
            event: ModelStreamEvent::MessageStart {
                response_id: Some("msg_secret_id_must_not_leak".into()),
                model: Some("claude-sonnet-4-5-20250929".into()),
                usage: Some(PartialUsage {
                    input_tokens: Some(12),
                    output_tokens: Some(1),
                    cache_read_tokens: Some(4),
                    cache_creation_tokens: Some(2),
                    reasoning_tokens: Some(9),
                    total_tokens: Some(21),
                }),
            },
        },
        AgentEvent::ModelStream {
            session_id: "s1".into(),
            step_index: 0,
            event: ModelStreamEvent::BlockStart {
                index: 1,
                kind: StreamBlockKind::RedactedThinking {
                    opaque: ReasoningOpaque {
                        protocol: ProtocolKind::AnthropicMessages,
                        payload: "redacted_opaque_must_not_leak_002".into(),
                        item_id: Some("item_must_not_leak".into()),
                    },
                },
            },
        },
        AgentEvent::ModelStream {
            session_id: "s1".into(),
            step_index: 0,
            event: ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::Other("custom sk-ant-api03-DELTASTOP".into())),
                usage: Some(PartialUsage {
                    output_tokens: Some(34),
                    ..PartialUsage::default()
                }),
            },
        },
        AgentEvent::ModelCompleted {
            session_id: "s1".into(),
            step_index: 0,
            response: ModelResponse {
                id: Some("msg_secret_id".into()),
                model: Some("claude-sonnet-4-5-20250929".into()),
                content: vec![
                    ContentBlock::Thinking {
                        text: "绝密思考 sk-ant-api03-THINKSECRET".into(),
                        opaque: Some(ReasoningOpaque {
                            protocol: ProtocolKind::AnthropicMessages,
                            payload: "sig_opaque_must_not_leak_003".into(),
                            item_id: Some("item_thinking_secret".into()),
                        }),
                    },
                    ContentBlock::RedactedThinking {
                        opaque: ReasoningOpaque {
                            protocol: ProtocolKind::OpenAiResponses,
                            payload: "enc_payload_must_not_leak_004".into(),
                            item_id: Some("item_redacted_secret".into()),
                        },
                    },
                    ContentBlock::Text {
                        text: "不应泄露进 model_finished 的正文".into(),
                    },
                ],
                stop_reason: StopReason::Other("custom sk-ant-api03-STOPSECRET99".into()),
                usage: TokenUsage {
                    input_tokens: 12,
                    output_tokens: 34,
                    ..TokenUsage::default()
                },
            },
            model: Some("claude-sonnet-4-5-20250929".into()),
            first_token_ms: Some(240),
            model_duration_ms: 1180,
        },
        AgentEvent::ToolCallStarted {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            tool_name: "read_file".into(),
            arguments: secret_args,
        },
        AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel: ToolOutputChannel::Stdout,
            text: "running 2 tests\n".into(),
        },
        AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel: ToolOutputChannel::Stderr,
            text: "export API_".into(),
        },
        AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel: ToolOutputChannel::Stderr,
            text: "KEY=sk-ant-api03-DELTASECRET02\n".into(),
        },
        AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel: ToolOutputChannel::Stdout,
            text:
                "-----BEGIN PRIVATE KEY-----\nMIIE_GOLDEN_PEM_SECRET\n-----END PRIVATE KEY-----\n"
                    .into(),
        },
        AgentEvent::ToolCallFinished {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            tool_name: "read_file".into(),
            output: ToolOutput {
                content: vec![
                    ToolResultContent::Text("ghp_StreamLeak0123456789abcdefABCD".into()),
                    ToolResultContent::Image(ImageSource::Url {
                        url: "https://u:p@img.example.com/a.png?X-Amz-Signature=sig".into(),
                    }),
                ],
                is_error: true,
            },
            duration_ms: 42,
        },
        AgentEvent::StepFinished {
            session_id: "s1".into(),
            step_index: 0,
            duration_ms: 1234,
            first_token_ms: Some(240),
            model_duration_ms: Some(1180),
            usage: TokenUsage {
                input_tokens: 12,
                output_tokens: 34,
                ..TokenUsage::default()
            },
            stop_reason: Some(StopReason::Other("custom".into())),
            model: Some("claude-sonnet-4-5-20250929".into()),
        },
    ];
    let mut line_redactor = new_tool_output_line_redactor();
    let mut seq: u64 = 0;
    let mut projected: Vec<Value> = Vec::new();
    for event in &events {
        match event {
            AgentEvent::ToolOutputDelta {
                step_index,
                tool_use_id,
                channel,
                text,
                ..
            } => {
                for clean_line in line_redactor.push((tool_use_id.clone(), *channel), text) {
                    let envelope = ChatStreamEnvelope {
                        session_id: "s1".into(),
                        run_id: "r1".into(),
                        seq,
                        event: ChatStreamEvent::ToolOutputDelta {
                            step_index: *step_index,
                            tool_use_id: tool_use_id.clone(),
                            channel: ToolOutputChannelDto::from(*channel),
                            text: clean_line,
                        },
                    };
                    seq += 1;
                    projected.push(serde_json::to_value(envelope).unwrap());
                }
            }
            _ => {
                if let AgentEvent::ToolCallFinished { tool_use_id, .. } = event {
                    finish_tool_output_redactor(&mut line_redactor, tool_use_id);
                }
                let envelope = ChatStreamEnvelope {
                    session_id: "s1".into(),
                    run_id: "r1".into(),
                    seq,
                    event: project_agent_event(event).expect("T-019 事件必须投影"),
                };
                seq += 1;
                projected.push(serde_json::to_value(envelope).unwrap());
            }
        }
    }
    assert_eq!(Value::Array(projected.clone()), golden["streamEvents"]);

    // model_progress（含 firstTokenMs）黄金样本双向序列化一致且零 null、零空 usage。
    let first_token_progress = ChatStreamEnvelope {
        session_id: "s1".into(),
        run_id: "r1".into(),
        seq: 2,
        event: ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: None,
            first_token_ms: Some(240),
            usage: None,
        },
    };
    let first_token_val = serde_json::to_value(&first_token_progress).unwrap();
    assert_eq!(first_token_val, golden["modelProgressFirstToken"]);
    assert_no_json_null(&first_token_val, "modelProgressFirstToken");
    assert_no_empty_usage_object(&first_token_val, "modelProgressFirstToken");

    // redacted_thinking 信封只含位置字段，任何结构化密文键都不得出现。
    let keys: Vec<&str> = projected[2]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        vec![
            "blockIndex",
            "runId",
            "seq",
            "sessionId",
            "stepIndex",
            "type"
        ]
    );
    let raw = serde_json::to_string(&projected).unwrap();
    for leak in [
        "\"opaque\"",
        "\"payload\"",
        "\"item_id\"",
        "\"data\"",
        "\"signature\"",
        "\"responseId\"",
        "\"response_id\"",
        "msg_secret_id_must_not_leak",
        "DELTASTOP",
        "redacted_opaque_must_not_leak_002",
        "sig_opaque_must_not_leak_003",
        "enc_payload_must_not_leak_004",
        "item_must_not_leak",
        "item_thinking_secret",
        "item_redacted_secret",
        "不应泄露进 model_finished 的正文",
        "THINKSECRET",
        "STOPSECRET99",
        "sk-ant-api03-STREAMSECRET01",
        "sk-ant-api03-DELTASECRET02",
        "MIIE_GOLDEN_PEM_SECRET",
        "user:pw@",
        "ghp_StreamLeak",
        "u:p@",
        "X-Amz-Signature=sig",
    ] {
        assert!(!raw.contains(leak), "流事件泄露 `{leak}`：{raw}");
    }

    let finished: ChatStreamEnvelope = serde_json::from_value(projected[9].clone()).unwrap();
    match finished.event {
        ChatStreamEvent::ToolCallFinished {
            output: ToolOutputDto { is_error, content },
            duration_ms,
            ..
        } => {
            assert!(is_error);
            assert_eq!(duration_ms, 42);
            assert!(
                matches!(&content[0], ToolResultContentDto::Text { text } if text.contains("[REDACTED]"))
            );
        }
        other => panic!("预期 tool_call_finished，实际 {other:?}"),
    }

    // T-033：AgentEvent::ToolOutputDelta 须经 T-034 行缓冲脱敏后才能出 Rust，project_agent_event 显式返回 None。
    for channel in [ToolOutputChannel::Stdout, ToolOutputChannel::Stderr] {
        let delta_event = AgentEvent::ToolOutputDelta {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-1".into(),
            channel,
            text: "partial output\n".into(),
        };
        assert_eq!(
            project_agent_event(&delta_event),
            None,
            "ToolOutputDelta 未经行缓冲脱敏前不得直接经 project_agent_event 下发"
        );
    }
    assert_eq!(
        serde_json::to_value(StopReasonDto::Other("x".into())).unwrap(),
        json!({ "kind": "other", "value": "x" })
    );
}

#[test]
fn workspace_and_approval_dtos_and_stream_events_align_with_golden_fixture_and_redact_secrets() {
    let golden = golden_fixture();

    let ws_input: SetSessionWorkspaceInput =
        serde_json::from_value(golden["setSessionWorkspaceInput"].clone())
            .expect("黄金 SetSessionWorkspaceInput 应反序列化成功");
    assert_eq!(ws_input.session_id, "sess-golden-1");
    assert_eq!(ws_input.workspace_root.as_deref(), Some("/repo/zach-agent"));
    assert!(
        serde_json::from_value::<SetSessionWorkspaceInput>(json!({
            "sessionId": "s1",
            "workspace_root": "/repo"
        }))
        .is_err(),
        "SetSessionWorkspaceInput 必须拒绝 snake_case 或未知字段"
    );

    let ws_summary = SessionSummaryDto::from_record(
        SessionRecord {
            id: "sess-golden-ws".into(),
            title: "绑定工作区会话".into(),
            model: Some("claude-sonnet-4-5".into()),
            workspace_root: Some("/repo/zach-agent".into()),
            created_at_ms: 1_733_300_000_000,
            updated_at_ms: 1_733_300_050_000,
        },
        false,
    );
    assert_eq!(
        serde_json::to_value(&ws_summary).unwrap(),
        golden["sessionSummaryWithWorkspace"]
    );

    let resolve_input: ResolveApprovalInput =
        serde_json::from_value(golden["resolveApprovalInput"].clone())
            .expect("黄金 ResolveApprovalInput 应反序列化成功");
    assert_eq!(resolve_input.session_id, "sess-golden-1");
    assert_eq!(resolve_input.run_id, "run-golden-1");
    assert_eq!(resolve_input.tool_use_id, "tu-approval-1");
    assert_eq!(resolve_input.decision, ApprovalDecisionDto::Once);
    assert!(
        serde_json::from_value::<ResolveApprovalInput>(json!({
            "sessionId": "s1",
            "runId": "r1",
            "toolUseId": "tu-1",
            "decision": "always",
            "unexpected": 1
        }))
        .is_err(),
        "ResolveApprovalInput 必须拒绝未知字段"
    );
    assert_eq!(
        serde_json::to_value(ApprovalDecisionDto::Always).unwrap(),
        "always"
    );
    assert_eq!(
        serde_json::to_value(ApprovalDecisionDto::Deny).unwrap(),
        "deny"
    );
    assert_eq!(
        serde_json::to_value(ApprovalRiskLevelDto::High).unwrap(),
        "high"
    );
    assert_eq!(
        serde_json::to_value(ResolveApprovalAck { resolved: true }).unwrap(),
        golden["resolveApprovalAck"]
    );
    assert_eq!(
        serde_json::to_value(IpcError::invalid_workspace("工作区目录不存在或无法访问")).unwrap(),
        golden["invalidWorkspaceError"]
    );

    let raw_events = [
        AgentEvent::ApprovalRequested {
            request: ApprovalRequest {
                session_id: "s1".into(),
                step_index: 0,
                tool_use_id: "tu-approval-1".into(),
                tool_name: "terminal_exec".into(),
                arguments: json!({
                    "command": "git status",
                    "api_key": "sk-ant-api03-APPROVALARGSECRET"
                }),
                reason: "命令需确认 sk-ant-api03-APPROVALREASON12".into(),
                risk_level: RiskLevel::Medium,
            },
        },
        AgentEvent::ApprovalResolved {
            session_id: "s1".into(),
            step_index: 0,
            tool_use_id: "tu-approval-1".into(),
            approved: false,
            reason: Some("用户拒绝 sk-ant-api03-DENYREASON9999".into()),
        },
    ];
    let projected: Vec<Value> = raw_events
        .iter()
        .enumerate()
        .map(|(seq, ev)| {
            let env = ChatStreamEnvelope {
                session_id: "s1".into(),
                run_id: "r1".into(),
                seq: u64::try_from(seq).unwrap(),
                event: project_agent_event(ev).expect("审批事件必须投影"),
            };
            serde_json::to_value(env).unwrap()
        })
        .collect();
    assert_eq!(
        Value::Array(projected.clone()),
        golden["approvalStreamEvents"]
    );
    let raw_json = serde_json::to_string(&projected).unwrap();
    for leak in [
        "sk-ant-api03-APPROVALARGSECRET",
        "sk-ant-api03-APPROVALREASON12",
        "sk-ant-api03-DENYREASON9999",
    ] {
        assert!(
            !raw_json.contains(leak),
            "审批流事件泄露 `{leak}`：{raw_json}"
        );
    }
}

#[test]
fn multi_profile_and_security_policy_dtos_align_with_golden_fixture() {
    let golden = golden_fixture();

    let status = RuntimeStatusDto {
        platform: PlatformDto::Windows,
        active_profile_id: Some("ant-main".into()),
        active_model: Some("claude-sonnet-4-5".into()),
        reasoning_effort: Some(ReasoningEffortDto::High),
        supported_reasoning_efforts: vec![
            ReasoningEffortDto::Low,
            ReasoningEffortDto::Medium,
            ReasoningEffortDto::High,
            ReasoningEffortDto::XHigh,
            ReasoningEffortDto::Max,
        ],
        favorite_models: vec![ModelRefDto {
            profile_id: "ant-main".into(),
            model: "claude-sonnet-4-5".into(),
        }],
        recent_models: vec![
            ModelRefDto {
                profile_id: "ant-main".into(),
                model: "claude-sonnet-4-5".into(),
            },
            ModelRefDto {
                profile_id: "resp-official".into(),
                model: "gpt-5".into(),
            },
        ],
        max_steps: Some(32),
        provider_presets: list_provider_preset_dtos(),
        profiles: vec![
            ProviderProfileDto {
                id: "ant-main".into(),
                name: "Anthropic 主账号".into(),
                preset: ProviderPresetIdDto::Anthropic,
                protocol: ProtocolKindDto::AnthropicMessages,
                base_url: "https://api.anthropic.com".into(),
                custom: None,
                max_output_tokens: Some(8192),
                synced_models: vec!["claude-sonnet-4-5".into()],
                custom_models: vec!["claude-opus-4-1".into()],
                supports_model_listing: true,
                api_key_configured: true,
            },
            ProviderProfileDto {
                id: "chat-relay".into(),
                name: "OpenAI Chat 网关".into(),
                preset: ProviderPresetIdDto::Custom,
                protocol: ProtocolKindDto::OpenAiChatCompletions,
                base_url: "https://relay.example.com".into(),
                custom: Some(CustomConnectionDto {
                    protocol: ProtocolKindDto::OpenAiChatCompletions,
                    base_url: "https://relay.example.com".into(),
                    auth_mode: None,
                    include_usage: Some(true),
                }),
                max_output_tokens: None,
                synced_models: vec!["deepseek-chat".into()],
                custom_models: Vec::new(),
                supports_model_listing: true,
                api_key_configured: false,
            },
            ProviderProfileDto {
                id: "resp-official".into(),
                name: "OpenAI Responses".into(),
                preset: ProviderPresetIdDto::Openai,
                protocol: ProtocolKindDto::OpenAiResponses,
                base_url: "https://api.openai.com".into(),
                custom: None,
                max_output_tokens: None,
                synced_models: vec!["gpt-5".into()],
                custom_models: vec!["o4-mini".into()],
                supports_model_listing: true,
                api_key_configured: true,
            },
        ],
    };
    assert_eq!(
        serde_json::to_value(list_provider_preset_dtos()).unwrap(),
        golden["runtimeStatus"]["providerPresets"],
        "宿主静态预设注册表必须与黄金夹具 providerPresets 逐字段相等"
    );
    assert_eq!(
        serde_json::to_value(&status).unwrap(),
        golden["runtimeStatus"]
    );

    let save_profile: SaveProviderProfileInput =
        serde_json::from_value(golden["saveProviderProfileInput"].clone())
            .expect("黄金 SaveProviderProfileInput 应反序列化成功");
    assert_eq!(save_profile.id, "ant-relay");
    assert_eq!(save_profile.preset, ProviderPresetIdDto::Custom);
    assert_eq!(save_profile.activate, Some(true));
    assert_eq!(save_profile.max_output_tokens, None);
    assert_eq!(
        save_profile.custom,
        Some(CustomConnectionDto {
            protocol: ProtocolKindDto::AnthropicMessages,
            base_url: "https://relay.anthropic.example.com".into(),
            auth_mode: Some(AuthModeDto::Bearer),
            include_usage: None,
        })
    );

    let del_profile: DeleteProviderProfileInput =
        serde_json::from_value(golden["deleteProviderProfileInput"].clone()).unwrap();
    assert_eq!(del_profile.profile_id, "ant-relay");

    let set_active: SetActiveModelInput =
        serde_json::from_value(golden["setActiveModelInput"].clone()).unwrap();
    assert_eq!(set_active.profile_id, "resp-official");
    assert_eq!(set_active.model, "gpt-5");

    let set_effort: SetReasoningEffortInput =
        serde_json::from_value(golden["setReasoningEffortInput"].clone()).unwrap();
    assert_eq!(set_effort.effort, Some(ReasoningEffortDto::XHigh));
    let clear_effort: SetReasoningEffortInput =
        serde_json::from_value(golden["setReasoningEffortClearInput"].clone()).unwrap();
    assert_eq!(clear_effort.effort, None);
    assert!(
        serde_json::from_value::<SetReasoningEffortInput>(json!({
            "effort": "high",
            "unknown": 1
        }))
        .is_err(),
        "SetReasoningEffortInput 必须拒绝未知字段"
    );

    let set_fav: SetModelFavoriteInput =
        serde_json::from_value(golden["setModelFavoriteInput"].clone()).unwrap();
    assert_eq!(set_fav.profile_id, "ant-main");
    assert_eq!(set_fav.model, "claude-opus-4-1");
    assert!(set_fav.favorite);
    let remove_fav: SetModelFavoriteInput =
        serde_json::from_value(golden["setModelFavoriteRemoveInput"].clone()).unwrap();
    assert!(!remove_fav.favorite);
    assert!(
        serde_json::from_value::<SetModelFavoriteInput>(json!({
            "profileId": "ant-main",
            "model": "claude-opus-4-1",
            "favorite": true,
            "extra": 1
        }))
        .is_err(),
        "SetModelFavoriteInput 必须拒绝未知字段"
    );

    let set_steps: SetMaxStepsInput =
        serde_json::from_value(golden["setMaxStepsInput"].clone()).unwrap();
    assert_eq!(set_steps.max_steps, Some(32));
    let clear_steps: SetMaxStepsInput =
        serde_json::from_value(golden["setMaxStepsClearInput"].clone()).unwrap();
    assert_eq!(clear_steps.max_steps, None);
    assert!(
        serde_json::from_value::<SetMaxStepsInput>(json!({ "max_steps": 32 })).is_err(),
        "SetMaxStepsInput 必须拒绝 snake_case 或未知字段"
    );

    let sync_input: SyncProviderModelsInput =
        serde_json::from_value(golden["syncProviderModelsInput"].clone()).unwrap();
    assert_eq!(sync_input.profile_id.as_deref(), Some("ant-main"));
    assert_eq!(sync_input.preset, ProviderPresetIdDto::Anthropic);
    assert!(sync_input.custom.is_none());

    let sync_result = SyncProviderModelsResult {
        models: vec!["claude-sonnet-4-5".into(), "claude-opus-4-1".into()],
    };
    assert_eq!(
        serde_json::to_value(&sync_result).unwrap(),
        golden["syncProviderModelsResult"]
    );

    let refresh_input: RefreshProviderModelsInput =
        serde_json::from_value(golden["refreshProviderModelsInput"].clone())
            .expect("黄金 RefreshProviderModelsInput 应反序列化成功");
    assert_eq!(refresh_input.profile_id, "ant-main");
    let refresh_serialized = serde_json::to_value(&refresh_input).unwrap();
    assert_eq!(sorted_keys(&refresh_serialized), ["profileId"]);
    assert_eq!(refresh_serialized, golden["refreshProviderModelsInput"]);
    for rejected_refresh in [
        json!({ "profile_id": "ant-main" }),
        json!({ "profileId": "ant-main", "extra": true }),
        json!({ "profileId": "ant-main", "apiKey": "sk-forbidden" }),
        json!({}),
    ] {
        assert!(
            serde_json::from_value::<RefreshProviderModelsInput>(rejected_refresh.clone()).is_err(),
            "RefreshProviderModelsInput 必须拒绝蛇形字段、未知字段或缺失必填字段：{rejected_refresh}"
        );
    }

    let test_model_input: TestProviderModelInput =
        serde_json::from_value(golden["testProviderModelInput"].clone())
            .expect("黄金 TestProviderModelInput 应反序列化成功");
    assert_eq!(test_model_input.profile_id.as_deref(), Some("ant-main"));
    assert_eq!(test_model_input.preset, ProviderPresetIdDto::Anthropic);
    assert_eq!(test_model_input.model, "claude-sonnet-4-5");
    assert!(test_model_input.custom.is_none());
    assert!(test_model_input.api_key.is_none());

    let secret_probe: TestProviderModelInput = serde_json::from_value(json!({
        "preset": "anthropic",
        "apiKey": "sk-ant-probe-very-secret-9999",
        "model": "claude-sonnet-4-5"
    }))
    .expect("带临时 apiKey 的 TestProviderModelInput 应反序列化成功");
    let probe_debug = format!("{secret_probe:?}");
    assert!(
        !probe_debug.contains("sk-ant-probe-very-secret-9999"),
        "TestProviderModelInput Debug 不得输出明文密钥：{probe_debug}"
    );
    assert!(probe_debug.contains("[REDACTED]"));

    for rejected_probe in [
        json!({ "profile_id": "ant-main", "preset": "anthropic", "model": "claude-sonnet-4-5" }),
        json!({ "preset": "anthropic", "api_key": "sk-1", "model": "claude-sonnet-4-5" }),
        json!({ "preset": "anthropic", "model": "claude-sonnet-4-5", "extra": true }),
        json!({ "preset": "anthropic" }),
    ] {
        assert!(
            serde_json::from_value::<TestProviderModelInput>(rejected_probe.clone()).is_err(),
            "TestProviderModelInput 必须拒绝蛇形字段、未知字段或缺失必填字段：{rejected_probe}"
        );
    }

    let test_model_result = TestProviderModelResult {
        model: "claude-sonnet-4-5".into(),
        latency_ms: 318,
    };
    let test_result_json = serde_json::to_value(&test_model_result).unwrap();
    assert_eq!(sorted_keys(&test_result_json), ["latencyMs", "model"]);
    assert_eq!(test_result_json, golden["testProviderModelResult"]);

    let security_policy = SecurityPolicyDto {
        builtin_defaults: BuiltinToolDefaultsDto::default(),
        custom_rules: vec![
            CustomPolicyRuleDto {
                id: "rule-git-status".into(),
                effect: PolicyEffectKindDto::Allow,
                risk_level: None,
                tool_name: Some("terminal_exec".into()),
                workspace_boundary: WorkspaceBoundaryDto::Any,
                path_pattern: None,
                command_pattern: Some("git status*".into()),
                reason: "允许只读 git status".into(),
            },
            CustomPolicyRuleDto {
                id: "rule-docs-ask".into(),
                effect: PolicyEffectKindDto::Ask,
                risk_level: Some(ApprovalRiskLevelDto::Medium),
                tool_name: None,
                workspace_boundary: WorkspaceBoundaryDto::InsideWorkspace,
                path_pattern: Some("My Docs/**".into()),
                command_pattern: None,
                reason: "修改文档目录前二次确认".into(),
            },
        ],
        denied_path_patterns: DEFAULT_DENIED_PATH_PATTERNS
            .iter()
            .map(|p| (*p).to_owned())
            .collect(),
        default_denied_path_patterns: DEFAULT_DENIED_PATH_PATTERNS
            .iter()
            .map(|p| (*p).to_owned())
            .collect(),
        enable_high_risk_command_baseline: true,
    };
    assert_eq!(
        serde_json::to_value(&security_policy).unwrap(),
        golden["securityPolicy"]
    );

    let save_policy: SaveSecurityPolicyInput =
        serde_json::from_value(golden["saveSecurityPolicyInput"].clone()).unwrap();
    assert_eq!(
        save_policy.builtin_defaults.file_write,
        BuiltinToolPolicyActionDto::Allow
    );
    assert_eq!(
        save_policy.builtin_defaults.file_edit,
        BuiltinToolPolicyActionDto::Deny
    );
    assert_eq!(
        save_policy.denied_path_patterns,
        vec!["**/.env", "**/*.secret"]
    );

    // T-068 A7：TerminalShellsDto / SetTerminalShellInput 黄金契约、camelCase 与 deny_unknown_fields。
    let win_shells = TerminalShellsDto {
        selected: Some(TerminalShellPreferenceDto::GitBash),
        effective: Some(TerminalShellOptionDto {
            id: TerminalShellKindDto::GitBash,
            label: "Git Bash".into(),
            syntax: TerminalShellSyntaxDto::Posix,
            available: true,
            path: Some(r"C:\Program Files\Git\bin\bash.exe".into()),
        }),
        selected_unavailable: false,
        options: vec![
            TerminalShellOptionDto {
                id: TerminalShellKindDto::Pwsh,
                label: "PowerShell 7".into(),
                syntax: TerminalShellSyntaxDto::PowerShell,
                available: true,
                path: Some(r"C:\Program Files\PowerShell\7\pwsh.exe".into()),
            },
            TerminalShellOptionDto {
                id: TerminalShellKindDto::WindowsPowerShell,
                label: "Windows PowerShell 5.1".into(),
                syntax: TerminalShellSyntaxDto::PowerShell,
                available: true,
                path: Some(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into()),
            },
            TerminalShellOptionDto {
                id: TerminalShellKindDto::GitBash,
                label: "Git Bash".into(),
                syntax: TerminalShellSyntaxDto::Posix,
                available: true,
                path: Some(r"C:\Program Files\Git\bin\bash.exe".into()),
            },
        ],
    };
    let win_shells_val = serde_json::to_value(&win_shells).unwrap();
    assert_eq!(
        sorted_keys(&win_shells_val),
        ["effective", "options", "selected", "selectedUnavailable"]
    );
    assert_eq!(win_shells_val, golden["terminalShells"]);

    let unix_fallback = TerminalShellsDto {
        selected: Some(TerminalShellPreferenceDto::Zsh),
        effective: Some(TerminalShellOptionDto {
            id: TerminalShellKindDto::Sh,
            label: "/bin/sh".into(),
            syntax: TerminalShellSyntaxDto::Posix,
            available: true,
            path: Some("/bin/sh".into()),
        }),
        selected_unavailable: true,
        options: vec![
            TerminalShellOptionDto {
                id: TerminalShellKindDto::Bash,
                label: "bash".into(),
                syntax: TerminalShellSyntaxDto::Posix,
                available: true,
                path: Some("/bin/bash".into()),
            },
            TerminalShellOptionDto {
                id: TerminalShellKindDto::Zsh,
                label: "zsh".into(),
                syntax: TerminalShellSyntaxDto::Posix,
                available: false,
                path: None,
            },
        ],
    };
    assert_eq!(
        serde_json::to_value(&unix_fallback).unwrap(),
        golden["terminalShellsUnixFallback"]
    );

    let set_shell: SetTerminalShellInput =
        serde_json::from_value(golden["setTerminalShellInput"].clone()).unwrap();
    assert_eq!(set_shell.shell, Some(TerminalShellPreferenceDto::GitBash));
    let clear_shell: SetTerminalShellInput =
        serde_json::from_value(golden["setTerminalShellClearInput"].clone()).unwrap();
    assert_eq!(clear_shell.shell, None);
    for rejected in [
        json!({ "shell": "sh" }),
        json!({ "shell": "cmd" }),
        json!({ "shell": "gitBash", "extra": true }),
        json!({ "terminalShell": "gitBash" }),
    ] {
        assert!(
            serde_json::from_value::<SetTerminalShellInput>(rejected.clone()).is_err(),
            "SetTerminalShellInput 必须拒绝 sh/cmd 或未知字段：{rejected}"
        );
    }
}

fn assert_no_json_null(value: &Value, path: &str) {
    match value {
        Value::Null => panic!("禁止序列化为 JSON null（路径：{path}）"),
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                assert_no_json_null(item, &format!("{path}[{idx}]"));
            }
        }
        Value::Object(map) => {
            for (key, item) in map {
                assert_no_json_null(item, &format!("{path}.{key}"));
            }
        }
        Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

fn assert_no_empty_usage_object(value: &Value, path: &str) {
    match value {
        Value::Array(items) => {
            for (idx, item) in items.iter().enumerate() {
                assert_no_empty_usage_object(item, &format!("{path}[{idx}]"));
            }
        }
        Value::Object(map) => {
            if let Some(Value::Object(usage_map)) = map.get("usage") {
                assert!(
                    !usage_map.is_empty(),
                    "禁止序列化为空对象 \"usage\": {{}}（路径：{path}.usage）"
                );
            }
            for (key, item) in map {
                assert_no_empty_usage_object(item, &format!("{path}.{key}"));
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

#[test]
fn chat_stream_events_and_trace_step_dto_omit_none_without_json_null_and_preserve_model_priority() {
    // 1. 全量含 None 字段的 ChatStreamEvent 与 TraceStepDto 序列化结果递归不含 Value::Null 与空 "usage": {}（ADR-0018/0019）。
    let none_events = vec![
        ChatStreamEvent::StepStarted {
            step_index: 0,
            model: None,
        },
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: None,
            first_token_ms: None,
            usage: None,
        },
        ChatStreamEvent::ModelFinished {
            step_index: 0,
            model: None,
            first_token_ms: None,
            model_duration_ms: 42,
            usage: TokenUsageDto::default(),
            stop_reason: None,
        },
        ChatStreamEvent::StepFinished {
            step_index: 0,
            duration_ms: 42,
            first_token_ms: None,
            model_duration_ms: None,
            usage: TokenUsageDto::default(),
            stop_reason: None,
            model: None,
        },
        ChatStreamEvent::ApprovalResolved {
            step_index: 0,
            tool_use_id: "tu-1".into(),
            approved: true,
            reason: None,
        },
        ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            usage: TokenUsageDto::default(),
            finished_at_ms: 1_733_100_030_000,
            error: None,
        },
    ];
    for (idx, event) in none_events.into_iter().enumerate() {
        let envelope = ChatStreamEnvelope {
            session_id: "s1".into(),
            run_id: "r1".into(),
            seq: idx as u64,
            event,
        };
        let val = serde_json::to_value(&envelope).unwrap();
        assert_no_json_null(&val, &format!("none_events[{idx}]"));
        assert_no_empty_usage_object(&val, &format!("none_events[{idx}]"));
        assert!(val.get("model").is_none());
        assert!(val.get("firstTokenMs").is_none());
        assert!(val.get("stopReason").is_none());
    }

    let empty_step = TraceStepDto {
        id: "m1:step".into(),
        step_index: 0,
        model: None,
        duration_ms: None,
        first_token_ms: None,
        model_duration_ms: None,
        stop_reason: None,
        usage: None,
        thinking_text: None,
        has_redacted_thinking: None,
        text: None,
        tool_calls: Vec::new(),
        error: None,
        status: TraceStepStatusDto::Completed,
    };
    let empty_step_val = serde_json::to_value(&empty_step).unwrap();
    assert_no_json_null(&empty_step_val, "empty_step");
    for omitted in [
        "model",
        "durationMs",
        "firstTokenMs",
        "modelDurationMs",
        "stopReason",
        "usage",
        "thinkingText",
        "hasRedactedThinking",
        "text",
        "error",
    ] {
        assert!(
            empty_step_val.get(omitted).is_none(),
            "TraceStepDto None 字段 `{omitted}` 必须省略"
        );
    }

    // 2. project_agent_event 投影 ModelCompleted 时优先取权威 model（透传 before_model 改模），
    //    上游 response.model 为 None/空白时不丢失；两者皆空白时省略 model 键。
    let make_completed =
        |effective: Option<&str>, resp_model: Option<&str>| AgentEvent::ModelCompleted {
            session_id: "s1".into(),
            step_index: 0,
            response: ModelResponse {
                id: None,
                model: resp_model.map(str::to_owned),
                content: vec![ContentBlock::Text {
                    text: "正文不进 model_finished".into(),
                }],
                stop_reason: StopReason::EndTurn,
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                    ..TokenUsage::default()
                },
            },
            model: effective.map(str::to_owned),
            first_token_ms: None,
            model_duration_ms: 88,
        };

    let rewritten = project_agent_event(&make_completed(Some("gpt-4o-mini"), None))
        .expect("ModelCompleted 必须投影为 ModelFinished");
    assert_eq!(
        rewritten,
        ChatStreamEvent::ModelFinished {
            step_index: 0,
            model: Some("gpt-4o-mini".into()),
            first_token_ms: None,
            model_duration_ms: 88,
            usage: TokenUsageDto {
                input_tokens: 10,
                output_tokens: 5,
                ..TokenUsageDto::default()
            },
            stop_reason: Some(StopReasonDto::EndTurn),
        }
    );
    let rewritten_val = serde_json::to_value(&rewritten).unwrap();
    assert_no_json_null(&rewritten_val, "rewritten_model_finished");
    assert!(rewritten_val.get("content").is_none());
    assert!(rewritten_val.get("firstTokenMs").is_none());

    let fallback_resp =
        project_agent_event(&make_completed(Some("   "), Some("claude-sonnet-4-5")))
            .expect("空白 effective model 应回退到非空白 response.model");
    assert!(matches!(
        fallback_resp,
        ChatStreamEvent::ModelFinished { model: Some(ref m), .. } if m == "claude-sonnet-4-5"
    ));

    let both_blank = project_agent_event(&make_completed(Some("  "), Some("")))
        .expect("全空白模型仍应产出 ModelFinished 且省略 model");
    let both_blank_val = serde_json::to_value(&both_blank).unwrap();
    assert_no_json_null(&both_blank_val, "both_blank_model_finished");
    assert!(both_blank_val.get("model").is_none());

    // 3. fallback_step（无 Trace 兜底步）必须将 first_token_ms / model_duration_ms 置为 None 并省略。
    let detail_fallback = project_session_detail(
        plain_session(),
        &[
            user_q("u-fb", 0),
            stored(
                "a-fb",
                1,
                Role::Assistant,
                vec![ContentBlock::Thinking {
                    text: "仅消息落盘".into(),
                    opaque: None,
                }],
            ),
        ],
        &[],
        &[],
        false,
    );
    let fb_step = &detail_fallback.messages[1].steps[0];
    assert_eq!(fb_step.first_token_ms, None);
    assert_eq!(fb_step.model_duration_ms, None);
    let fb_val = serde_json::to_value(fb_step).unwrap();
    assert_no_json_null(&fb_val, "fallback_step");
}

#[test]
fn model_progress_projection_filters_placeholder_outputs_folds_empty_usage_and_skips_empty_frames()
{
    // 1. Anthropic MessageStart 仅含输入侧与占位 output_tokens：必须保留输入/缓存字段、过滤占位 output/reasoning/total。
    let start_with_usage = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageStart {
            response_id: Some("msg_internal_01".into()),
            model: Some("claude-sonnet-4-5-20250929".into()),
            usage: Some(PartialUsage {
                input_tokens: Some(1500),
                output_tokens: Some(2),
                cache_read_tokens: Some(1000),
                cache_creation_tokens: Some(180),
                reasoning_tokens: Some(5),
                total_tokens: Some(1502),
            }),
        },
    };
    let projected =
        project_agent_event(&start_with_usage).expect("MessageStart 应投影为 ModelProgress");
    assert_eq!(
        projected,
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: Some("claude-sonnet-4-5-20250929".into()),
            first_token_ms: None,
            usage: Some(PartialUsageDto {
                input_tokens: Some(1500),
                output_tokens: None,
                cache_read_tokens: Some(1000),
                cache_creation_tokens: Some(180),
                reasoning_tokens: None,
                total_tokens: None,
            }),
        }
    );
    let start_val = serde_json::to_value(&projected).unwrap();
    assert_no_json_null(&start_val, "start_with_usage");
    assert_no_empty_usage_object(&start_val, "start_with_usage");
    assert!(start_val.get("responseId").is_none());
    assert!(start_val.get("response_id").is_none());
    assert!(start_val["usage"].get("outputTokens").is_none());
    assert!(start_val["usage"].get("reasoningTokens").is_none());
    assert!(start_val["usage"].get("totalTokens").is_none());

    // 2. MessageStart 含非空白 model 但仅有占位 output_tokens：usage 必须折叠为 None，严禁输出 "usage": {}。
    let start_model_only = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageStart {
            response_id: Some("msg_internal_02".into()),
            model: Some("claude-sonnet-4-5-20250929".into()),
            usage: Some(PartialUsage {
                output_tokens: Some(1),
                ..PartialUsage::default()
            }),
        },
    };
    let projected_model_only =
        project_agent_event(&start_model_only).expect("含非空白模型名时应产出 ModelProgress");
    assert_eq!(
        projected_model_only,
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: Some("claude-sonnet-4-5-20250929".into()),
            first_token_ms: None,
            usage: None,
        }
    );
    let model_only_val = serde_json::to_value(&projected_model_only).unwrap();
    assert_no_json_null(&model_only_val, "start_model_only");
    assert_no_empty_usage_object(&model_only_val, "start_model_only");
    assert!(model_only_val.get("usage").is_none());

    // 3. 空/空白 MessageStart（即使带占位 output_tokens）与全空 MessageDelta 必须返回 None。
    let empty_start = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageStart {
            response_id: Some("msg_empty".into()),
            model: Some("   ".into()),
            usage: Some(PartialUsage {
                output_tokens: Some(1),
                ..PartialUsage::default()
            }),
        },
    };
    assert_eq!(project_agent_event(&empty_start), None);

    let empty_delta = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(PartialUsage::default()),
        },
    };
    assert_eq!(project_agent_event(&empty_delta), None);

    // 4. 非空 MessageDelta 透传真实用量且零 null。
    let real_delta = AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(PartialUsage {
                output_tokens: Some(88),
                reasoning_tokens: Some(20),
                ..PartialUsage::default()
            }),
        },
    };
    let projected_delta = project_agent_event(&real_delta).expect("非空 MessageDelta 应投影");
    assert_eq!(
        projected_delta,
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: None,
            first_token_ms: None,
            usage: Some(PartialUsageDto {
                output_tokens: Some(88),
                reasoning_tokens: Some(20),
                ..PartialUsageDto::default()
            }),
        }
    );
    let delta_val = serde_json::to_value(&projected_delta).unwrap();
    assert_no_json_null(&delta_val, "real_delta");
    assert_no_empty_usage_object(&delta_val, "real_delta");
}

#[tokio::test]
async fn live_model_progress_tracker_propagates_rewritten_model_and_first_token_before_deltas() {
    struct RewriteModelHook(&'static str);
    impl Hook for RewriteModelHook {
        fn before_model<'a>(
            &'a self,
            _step_index: u32,
            request: &'a mut ModelRequest,
        ) -> BoxFuture<'a, Result<(), CoreError>> {
            request.model = self.0.to_owned();
            Box::pin(std::future::ready(Ok(())))
        }
    }

    // 场景 A：before_model 改模 + MessageStart { model: None, usage: None } + BlockStart(ToolUse) 触发首字。
    let tracker = LiveModelProgressTracker::new();
    let rewrite = RewriteModelHook("gpt-4o-mini");
    let tracker_hook = tracker.hook();

    let step0_started = tracker.project_event(&AgentEvent::StepStarted {
        session_id: "s1".into(),
        step_index: 0,
        model: Some("router-auto".into()),
    });
    assert_eq!(
        step0_started,
        vec![ChatStreamEvent::StepStarted {
            step_index: 0,
            model: Some("router-auto".into()),
        }]
    );

    let mut req = ModelRequest {
        model: "router-auto".into(),
        system: None,
        messages: Vec::new(),
        tools: Vec::new(),
        max_tokens: None,
        temperature: None,
        stop_sequences: Vec::new(),
        reasoning: None,
    };
    rewrite.before_model(0, &mut req).await.unwrap();
    tracker_hook.before_model(0, &mut req).await.unwrap();

    // 上游 MessageStart 未带 model 与 usage：必须透传改模后的 "gpt-4o-mini"。
    let after_start = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::MessageStart {
            response_id: Some("resp_1".into()),
            model: None,
            usage: None,
        },
    });
    assert_eq!(
        after_start,
        vec![ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: Some("gpt-4o-mini".into()),
            first_token_ms: None,
            usage: None,
        }]
    );

    // 非首字事件（空 BlockStart(Text)、空增量、ThinkingOpaque）不得触发首字。
    for non_trigger in [
        ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::Text,
        },
        ModelStreamEvent::BlockStart {
            index: 1,
            kind: StreamBlockKind::Thinking,
        },
        ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text(String::new()),
        },
        ModelStreamEvent::BlockDelta {
            index: 1,
            delta: StreamBlockDelta::Thinking(String::new()),
        },
        ModelStreamEvent::BlockDelta {
            index: 1,
            delta: StreamBlockDelta::ThinkingOpaque(ReasoningOpaque {
                protocol: ProtocolKind::AnthropicMessages,
                payload: "sig_hidden".into(),
                item_id: None,
            }),
        },
    ] {
        let emitted = tracker.project_event(&AgentEvent::ModelStream {
            session_id: "s1".into(),
            step_index: 0,
            event: non_trigger,
        });
        assert!(
            emitted.iter().all(|ev| !matches!(
                ev,
                ChatStreamEvent::ModelProgress {
                    first_token_ms: Some(_),
                    ..
                }
            )),
            "非首字事件不得触发 first_token_ms：{emitted:?}"
        );
    }

    tokio::time::sleep(std::time::Duration::from_millis(15)).await;

    // BlockStart(ToolUse) 无对应前端正文事件，但必须立即发出带 first_token_ms 的 ModelProgress。
    let after_tool_start = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::BlockStart {
            index: 2,
            kind: StreamBlockKind::ToolUse {
                id: "tu-1".into(),
                name: "file_read".into(),
            },
        },
    });
    assert_eq!(after_tool_start.len(), 1);
    assert!(matches!(
        &after_tool_start[0],
        ChatStreamEvent::ModelProgress {
            step_index: 0,
            model: None,
            first_token_ms: Some(ms),
            usage: None,
        } if *ms >= 10
    ));

    // 后续 ToolInputJson 与 TextDelta 不得重复触发首字。
    let after_tool_json = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 0,
        event: ModelStreamEvent::BlockDelta {
            index: 2,
            delta: StreamBlockDelta::ToolInputJson("{\"path\":\"README.md\"}".into()),
        },
    });
    assert!(after_tool_json.is_empty());

    // 场景 B：第 1 步跳过 MessageStart，改模后直接收到首个 Text 增量：
    // ModelProgress(model + first_token_ms) 必须严格排在 TextDelta 之前。
    let _ = tracker.project_event(&AgentEvent::StepStarted {
        session_id: "s1".into(),
        step_index: 1,
        model: Some("router-auto".into()),
    });
    req.model = "router-auto".into();
    rewrite.before_model(1, &mut req).await.unwrap();
    tracker_hook.before_model(1, &mut req).await.unwrap();

    let after_first_text = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 1,
        event: ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("你好".into()),
        },
    });
    assert_eq!(after_first_text.len(), 2);
    assert!(matches!(
        &after_first_text[0],
        ChatStreamEvent::ModelProgress {
            step_index: 1,
            model: Some(m),
            first_token_ms: Some(_),
            usage: None,
        } if m == "gpt-4o-mini"
    ));
    assert_eq!(
        after_first_text[1],
        ChatStreamEvent::TextDelta {
            step_index: 1,
            block_index: 0,
            delta: "你好".into(),
        }
    );

    // 同一第 1 步后续正文增量不再重复发射 ModelProgress。
    let after_second_text = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 1,
        event: ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::Text("世界".into()),
        },
    });
    assert_eq!(
        after_second_text,
        vec![ChatStreamEvent::TextDelta {
            step_index: 1,
            block_index: 0,
            delta: "世界".into(),
        }]
    );

    // 场景 C：ToolInputJson("") 不触发首字，非空 ToolInputJson 首次触发；
    // RedactedThinking 作为首块时 ModelProgress 严格先于 RedactedThinking。
    let _ = tracker.project_event(&AgentEvent::StepStarted {
        session_id: "s1".into(),
        step_index: 2,
        model: Some("claude-sonnet-4-5".into()),
    });
    let empty_tool_json = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 2,
        event: ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson(String::new()),
        },
    });
    assert!(empty_tool_json.is_empty(), "空 ToolInputJson 不得触发首字");
    let first_tool_json = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 2,
        event: ModelStreamEvent::BlockDelta {
            index: 0,
            delta: StreamBlockDelta::ToolInputJson("{\"a\":1}".into()),
        },
    });
    assert!(matches!(
        first_tool_json.as_slice(),
        [ChatStreamEvent::ModelProgress {
            step_index: 2,
            model: None,
            first_token_ms: Some(_),
            usage: None,
        }]
    ));

    let _ = tracker.project_event(&AgentEvent::StepStarted {
        session_id: "s1".into(),
        step_index: 3,
        model: Some("claude-sonnet-4-5".into()),
    });
    let redacted_first = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 3,
        event: ModelStreamEvent::BlockStart {
            index: 0,
            kind: StreamBlockKind::RedactedThinking {
                opaque: ReasoningOpaque {
                    protocol: ProtocolKind::AnthropicMessages,
                    payload: "opaque_secret".into(),
                    item_id: None,
                },
            },
        },
    });
    assert_eq!(redacted_first.len(), 2);
    assert!(matches!(
        &redacted_first[0],
        ChatStreamEvent::ModelProgress {
            step_index: 3,
            model: None,
            first_token_ms: Some(_),
            usage: None,
        }
    ));
    assert_eq!(
        redacted_first[1],
        ChatStreamEvent::RedactedThinking {
            step_index: 3,
            block_index: 0,
        }
    );

    // 场景 D：LiveModelProgressTracker 处理 MessageDelta：
    // 透传 output_tokens/reasoning_tokens/total_tokens、消费未下发的改模模型名、全空时返回空。
    let _ = tracker.project_event(&AgentEvent::StepStarted {
        session_id: "s1".into(),
        step_index: 4,
        model: Some("router-auto".into()),
    });
    req.model = "router-auto".into();
    rewrite.before_model(4, &mut req).await.unwrap();
    tracker_hook.before_model(4, &mut req).await.unwrap();

    let delta_with_rewrite = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 4,
        event: ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(PartialUsage {
                output_tokens: Some(64),
                reasoning_tokens: Some(12),
                total_tokens: Some(164),
                ..PartialUsage::default()
            }),
        },
    });
    assert_eq!(
        delta_with_rewrite,
        vec![ChatStreamEvent::ModelProgress {
            step_index: 4,
            model: Some("gpt-4o-mini".into()),
            first_token_ms: None,
            usage: Some(PartialUsageDto {
                output_tokens: Some(64),
                reasoning_tokens: Some(12),
                total_tokens: Some(164),
                ..PartialUsageDto::default()
            }),
        }]
    );
    let empty_delta_after = tracker.project_event(&AgentEvent::ModelStream {
        session_id: "s1".into(),
        step_index: 4,
        event: ModelStreamEvent::MessageDelta {
            stop_reason: Some(StopReason::EndTurn),
            usage: Some(PartialUsage::default()),
        },
    });
    assert!(empty_delta_after.is_empty());
}

#[test]
fn live_model_progress_first_token_variant_matrix_covers_all_stream_events() {
    let opaque = ReasoningOpaque {
        protocol: ProtocolKind::AnthropicMessages,
        payload: "sig".into(),
        item_id: None,
    };
    let matrix: Vec<(&str, ModelStreamEvent, bool)> = vec![
        (
            "message_start",
            ModelStreamEvent::MessageStart {
                response_id: None,
                model: None,
                usage: None,
            },
            false,
        ),
        (
            "block_start_text",
            ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Text,
            },
            false,
        ),
        (
            "block_start_thinking",
            ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::Thinking,
            },
            false,
        ),
        (
            "block_start_redacted_thinking",
            ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::RedactedThinking {
                    opaque: opaque.clone(),
                },
            },
            true,
        ),
        (
            "block_start_tool_use",
            ModelStreamEvent::BlockStart {
                index: 0,
                kind: StreamBlockKind::ToolUse {
                    id: "tu".into(),
                    name: "demo".into(),
                },
            },
            true,
        ),
        (
            "delta_text_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text(String::new()),
            },
            false,
        ),
        (
            "delta_text_non_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Text("a".into()),
            },
            true,
        ),
        (
            "delta_thinking_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Thinking(String::new()),
            },
            false,
        ),
        (
            "delta_thinking_non_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::Thinking("t".into()),
            },
            true,
        ),
        (
            "delta_thinking_opaque",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::ThinkingOpaque(opaque),
            },
            false,
        ),
        (
            "delta_tool_json_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::ToolInputJson(String::new()),
            },
            false,
        ),
        (
            "delta_tool_json_non_empty",
            ModelStreamEvent::BlockDelta {
                index: 0,
                delta: StreamBlockDelta::ToolInputJson("{}".into()),
            },
            true,
        ),
        (
            "block_stop",
            ModelStreamEvent::BlockStop { index: 0 },
            false,
        ),
        (
            "message_delta",
            ModelStreamEvent::MessageDelta {
                stop_reason: Some(StopReason::EndTurn),
                usage: None,
            },
            false,
        ),
        ("message_stop", ModelStreamEvent::MessageStop, false),
    ];

    for (idx, (name, stream_event, expected_ft)) in matrix.into_iter().enumerate() {
        let tracker = LiveModelProgressTracker::new();
        let step_index = u32::try_from(idx).unwrap();
        let _ = tracker.project_event(&AgentEvent::StepStarted {
            session_id: "s-m".into(),
            step_index,
            model: Some("claude-sonnet-4-5".into()),
        });
        let emitted = tracker.project_event(&AgentEvent::ModelStream {
            session_id: "s-m".into(),
            step_index,
            event: stream_event,
        });
        let got_ft = emitted.iter().any(|ev| {
            matches!(
                ev,
                ChatStreamEvent::ModelProgress {
                    first_token_ms: Some(_),
                    ..
                }
            )
        });
        assert_eq!(got_ft, expected_ft, "变体 `{name}` 首字判定不符");
    }
}

#[test]
fn rewind_dtos_and_timestamp_projection_align_with_shared_golden_fixture() {
    let golden = golden_fixture();

    // 1. RewindSessionInput 严格 camelCase + deny_unknown_fields
    let rewind_in: RewindSessionInput =
        serde_json::from_value(golden["rewindSessionInput"].clone())
            .expect("黄金 RewindSessionInput 应反序列化成功");
    assert_eq!(rewind_in.session_id, "sess-golden-1");
    assert_eq!(rewind_in.message_id, "sess-golden-1:msg:0");
    for rejected in [
        json!({ "session_id": "s1", "messageId": "m1" }),
        json!({ "sessionId": "s1", "message_id": "m1" }),
        json!({ "sessionId": "s1", "messageId": "m1", "extra": true }),
    ] {
        assert!(
            serde_json::from_value::<RewindSessionInput>(rejected.clone()).is_err(),
            "RewindSessionInput 必须拒绝非法或未知字段：{rejected}"
        );
    }

    // 2. RewindPreviewDto（正常态省略 blockedReason 与非超限条目的 unrestorableByteLen；阻断态保留 blockedReason）
    let preview = RewindPreviewDto {
        session_id: "sess-golden-1".into(),
        message_id: "sess-golden-1:msg:0".into(),
        target_content: "重做这一步".into(),
        removed_user_turns: 2,
        subsequent_user_turns: 1,
        affected_files: vec![
            RewindAffectedFileDto {
                display_path: "src/main.rs".into(),
                canonical_path: "/repo/app/src/main.rs".into(),
                workspace_root: "/repo/app".into(),
                inside_workspace: true,
                action: RewindFileActionDto::Restore,
                unrestorable_byte_len: None,
            },
            RewindAffectedFileDto {
                display_path: "notes/new.md".into(),
                canonical_path: "/repo/app/notes/new.md".into(),
                workspace_root: "/repo/app".into(),
                inside_workspace: true,
                action: RewindFileActionDto::Delete,
                unrestorable_byte_len: None,
            },
            RewindAffectedFileDto {
                display_path: "/outside/big.bin".into(),
                canonical_path: "/outside/big.bin".into(),
                workspace_root: "/repo/app".into(),
                inside_workspace: false,
                action: RewindFileActionDto::Unrestorable,
                unrestorable_byte_len: Some(3_145_728),
            },
        ],
        has_terminal_exec: true,
        blocked_reason: None,
    };
    let preview_val = serde_json::to_value(&preview).unwrap();
    assert_eq!(preview_val, golden["rewindPreview"]);
    assert_no_json_null(&preview_val, "rewindPreview");

    let blocked_preview = RewindPreviewDto {
        session_id: "sess-golden-1".into(),
        message_id: "sess-golden-1:msg:0".into(),
        target_content: "重做这一步".into(),
        removed_user_turns: 1,
        subsequent_user_turns: 0,
        affected_files: Vec::new(),
        has_terminal_exec: false,
        blocked_reason: Some("历史工作区目录不可用".into()),
    };
    assert_eq!(
        serde_json::to_value(&blocked_preview).unwrap(),
        golden["rewindPreviewBlocked"]
    );

    // 3. RewindSessionResultDto
    let result = RewindSessionResultDto {
        detail: SessionDetailDto {
            session: SessionSummaryDto {
                id: "sess-golden-1".into(),
                title: "重构存储层契约".into(),
                model: Some("claude-sonnet-4-5".into()),
                workspace_root: Some("/repo/app".into()),
                created_at_ms: 1_733_100_000_000,
                updated_at_ms: 1_733_100_000_000,
                is_active: false,
            },
            messages: Vec::new(),
            is_active: false,
        },
        restored_prompt: "重做这一步".into(),
        restored_file_count: 1,
        deleted_file_count: 1,
        skipped_unrestorable_count: 1,
    };
    assert_eq!(
        serde_json::to_value(&result).unwrap(),
        golden["rewindSessionResult"]
    );

    // 4. UserMessagePersisted -> UserMessageCommitted 与 RunFinished.finishedAtMs 对齐黄金夹具
    let committed = project_agent_event(&AgentEvent::UserMessagePersisted {
        session_id: "s1".into(),
        message_id: "s1:msg:0".into(),
        turn_seq: 0,
        created_at_ms: 1_733_100_010_000,
    })
    .expect("UserMessagePersisted 必须投影为 UserMessageCommitted");
    let committed_env = ChatStreamEnvelope {
        session_id: "s1".into(),
        run_id: "r1".into(),
        seq: 1,
        event: committed,
    };
    assert_eq!(
        serde_json::to_value(&committed_env).unwrap(),
        golden["userMessageCommittedEvent"]
    );

    let finished_env = ChatStreamEnvelope {
        session_id: "s1".into(),
        run_id: "r1".into(),
        seq: 11,
        event: ChatStreamEvent::RunFinished {
            outcome: RunFinishedOutcomeDto::Completed,
            usage: TokenUsageDto {
                input_tokens: 12,
                output_tokens: 34,
                ..TokenUsageDto::default()
            },
            finished_at_ms: 1_733_100_030_000,
            error: None,
        },
    };
    assert_eq!(
        serde_json::to_value(&finished_env).unwrap(),
        golden["runFinishedEvent"]
    );

    // 5. 步间取消显式 TurnOutcomeRecord 的 finished_at_ms 成为助手回合最终时间且不产生多余伪步骤
    let boundary_detail = project_session_detail(
        plain_session(),
        &[
            user_q("s-b:msg:0", 0),
            StoredMessage {
                id: "s-b:msg:1".into(),
                session_id: "s-plain".into(),
                seq: 1,
                message: Message {
                    role: Role::Assistant,
                    content: vec![ContentBlock::Text {
                        text: "第 0 步回复".into(),
                    }],
                },
                created_at_ms: 1_733_500_001_000,
            },
        ],
        &[TraceEntry {
            id: "run-b:step:0".into(),
            session_id: "s-plain".into(),
            run_id: "run-b".into(),
            turn_seq: 0,
            step_index: 0,
            status: TraceStepStatus::Completed,
            error: None,
            model: Some("claude-sonnet-4-5".into()),
            duration_ms: 200,
            first_token_ms: Some(50),
            model_duration_ms: Some(150),
            stop_reason: Some(StopReason::ToolUse),
            usage: TokenUsage::default(),
            tool_calls: Vec::new(),
            created_at_ms: 1_733_500_002_000,
        }],
        &[TurnOutcomeRecord {
            session_id: "s-plain".into(),
            turn_seq: 0,
            run_id: "run-b".into(),
            outcome: RunOutcome::Cancelled,
            finished_at_ms: 1_733_500_009_000,
        }],
        false,
    );
    assert_eq!(boundary_detail.messages.len(), 2);
    assert_eq!(boundary_detail.messages[1].steps.len(), 1);
    assert_eq!(
        boundary_detail.messages[1].status,
        Some(RunFinishedOutcomeDto::Cancelled)
    );
    assert_eq!(
        boundary_detail.messages[1].created_at_ms, 1_733_500_009_000,
        "助手回合最终时间必须取显式 TurnOutcomeRecord.finished_at_ms"
    );
}
